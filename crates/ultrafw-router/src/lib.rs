//! Zero-allocation-lookup trie router used by UltraFW.
//!
//! Routes are grouped into one trie per HTTP method so dispatch never has to
//! branch on the method while walking the tree. Each trie node keeps static
//! children (exact byte-slice match, tried first), an optional `:param`
//! child, and an optional `*wildcard` catch-all. Registration (`insert`)
//! allocates; lookup (`find`) never allocates — extracted parameters are
//! returned as byte offsets into the caller's path string, not owned copies.

use std::array;

/// Maximum number of path parameters a single route may capture.
///
/// Chosen generously for real-world APIs while keeping [`Params`] a small,
/// `Copy`, stack-only value (no heap allocation per request).
pub const MAX_PARAMS: usize = 8;

/// HTTP methods known to the router.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
}

impl Method {
    /// Number of supported methods; also the width of [`Router`]'s trie array.
    pub const COUNT: usize = 7;

    #[inline]
    const fn index(self) -> usize {
        self as usize
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
            Method::Head => "HEAD",
            Method::Options => "OPTIONS",
        }
    }
}

impl std::str::FromStr for Method {
    type Err = ();

    /// Parses a method from its uppercase ASCII name (e.g. `"GET"`).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "GET" => Method::Get,
            "POST" => Method::Post,
            "PUT" => Method::Put,
            "PATCH" => Method::Patch,
            "DELETE" => Method::Delete,
            "HEAD" => Method::Head,
            "OPTIONS" => Method::Options,
            _ => return Err(()),
        })
    }
}

/// A captured `:param` or `*wildcard`.
///
/// Parameter *names* come from route patterns, which the router requires to
/// be `&'static str` (i.e. string literals) — this lets `Params` be a plain
/// `'static`, `Copy`, stack-only value with no lifetime tying it to the
/// `Router` or the request. Combine with the request path used for
/// [`Router::find`] via [`Params::get`] to get the matched substring.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    names: [&'static str; MAX_PARAMS],
    spans: [(u32, u32); MAX_PARAMS],
    len: u8,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            names: [""; MAX_PARAMS],
            spans: [(0, 0); MAX_PARAMS],
            len: 0,
        }
    }
}

impl Params {
    #[inline]
    fn push(&mut self, name: &'static str, start: u32, end: u32) {
        let i = self.len as usize;
        if i < MAX_PARAMS {
            self.names[i] = name;
            self.spans[i] = (start, end);
            self.len += 1;
        }
    }

    /// Looks up a captured parameter by name, slicing it out of `path`
    /// (the same path string passed to [`Router::find`]) with no allocation.
    pub fn get<'p>(&self, path: &'p str, name: &str) -> Option<&'p str> {
        for i in 0..self.len as usize {
            if self.names[i] == name {
                let (s, e) = self.spans[i];
                return Some(&path[s as usize..e as usize]);
            }
        }
        None
    }

    /// Iterates over all captured `(name, value)` pairs.
    pub fn iter<'s, 'p>(&'s self, path: &'p str) -> impl Iterator<Item = (&'static str, &'p str)> + 's
    where
        'p: 's,
    {
        (0..self.len as usize).map(move |i| {
            let (s, e) = self.spans[i];
            (self.names[i], &path[s as usize..e as usize])
        })
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }
}

/// A successful route match: the registered value plus captured parameters.
pub struct Matched<'n, T> {
    pub value: &'n T,
    pub params: Params,
}

enum Segment {
    Static(&'static str),
    Param(&'static str),
    Wildcard(&'static str),
}

fn parse_segments(pattern: &'static str) -> Vec<Segment> {
    pattern
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            if let Some(rest) = s.strip_prefix(':') {
                Segment::Param(rest)
            } else if let Some(rest) = s.strip_prefix('*') {
                Segment::Wildcard(if rest.is_empty() { "*" } else { rest })
            } else {
                Segment::Static(s)
            }
        })
        .collect()
}

struct Node<T> {
    static_children: Vec<(&'static str, Node<T>)>,
    param_child: Option<(&'static str, Box<Node<T>>)>,
    wildcard_child: Option<(&'static str, T)>,
    value: Option<T>,
}

impl<T> Node<T> {
    fn new() -> Self {
        Self {
            static_children: Vec::new(),
            param_child: None,
            wildcard_child: None,
            value: None,
        }
    }

    fn insert(&mut self, segments: &[Segment], value: T) {
        match segments.split_first() {
            None => self.value = Some(value),
            Some((Segment::Static(s), rest)) => {
                if let Some((_, child)) = self.static_children.iter_mut().find(|(k, _)| k == s) {
                    child.insert(rest, value);
                } else {
                    let mut child = Node::new();
                    child.insert(rest, value);
                    self.static_children.push((*s, child));
                }
            }
            Some((Segment::Param(name), rest)) => {
                if self.param_child.is_none() {
                    self.param_child = Some((*name, Box::new(Node::new())));
                }
                let (existing, child) = self.param_child.as_mut().unwrap();
                assert_eq!(
                    *existing, *name,
                    "conflicting parameter name at the same path position: `:{}` vs `:{}`",
                    existing, name
                );
                child.insert(rest, value);
            }
            Some((Segment::Wildcard(name), rest)) => {
                assert!(rest.is_empty(), "a wildcard segment must be the last one");
                self.wildcard_child = Some((*name, value));
            }
        }
    }
}

/// Locates the next `/`-delimited, non-empty segment starting at `pos`.
/// Returns `(start, end, next_pos)` byte offsets; never allocates.
#[inline]
fn next_segment(path: &str, mut pos: usize) -> Option<(usize, usize, usize)> {
    let bytes = path.as_bytes();
    while pos < bytes.len() && bytes[pos] == b'/' {
        pos += 1;
    }
    if pos >= bytes.len() {
        return None;
    }
    let start = pos;
    while pos < bytes.len() && bytes[pos] != b'/' {
        pos += 1;
    }
    Some((start, pos, pos))
}

fn match_node<'n, T>(
    node: &'n Node<T>,
    path: &str,
    pos: usize,
    params: &mut Params,
) -> Option<&'n T> {
    match next_segment(path, pos) {
        None => node.value.as_ref(),
        Some((start, end, next)) => {
            let seg = &path[start..end];

            for (key, child) in &node.static_children {
                if *key == seg {
                    if let Some(v) = match_node(child, path, next, params) {
                        return Some(v);
                    }
                }
            }

            if let Some((name, child)) = &node.param_child {
                let saved = params.len;
                params.push(name, start as u32, end as u32);
                if let Some(v) = match_node(child, path, next, params) {
                    return Some(v);
                }
                params.len = saved;
            }

            if let Some((name, value)) = &node.wildcard_child {
                params.push(name, start as u32, path.len() as u32);
                return Some(value);
            }

            None
        }
    }
}

/// A method-aware trie router mapping `(Method, path pattern)` to a value
/// `T` (typically a boxed handler). Cheap to look up, zero-copy on the hot
/// path: no allocation happens in [`Router::find`].
pub struct Router<T> {
    trees: [Node<T>; Method::COUNT],
}

impl<T> Default for Router<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Router<T> {
    pub fn new() -> Self {
        Self {
            trees: array::from_fn(|_| Node::new()),
        }
    }

    /// Registers `value` for `method` at `pattern`. Patterns use `:name` for
    /// a single path segment and a trailing `*name` (or bare `*`) for a
    /// catch-all. `pattern` must be `'static` (in practice always a string
    /// literal) so that captured parameter names never need a lifetime tied
    /// to the router. Allocates; call during startup, not per-request.
    pub fn insert(&mut self, method: Method, pattern: &'static str, value: T) {
        let segments = parse_segments(pattern);
        self.trees[method.index()].insert(&segments, value);
    }

    /// Looks up `path` under `method`. Allocation-free.
    pub fn find<'n>(&'n self, method: Method, path: &str) -> Option<Matched<'n, T>> {
        let node = &self.trees[method.index()];
        let mut params = Params::default();
        let value = match_node(node, path, 0, &mut params)?;
        Some(Matched { value, params })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_route() {
        let mut r = Router::new();
        r.insert(Method::Get, "/", 1);
        r.insert(Method::Get, "/users", 2);
        assert_eq!(*r.find(Method::Get, "/").unwrap().value, 1);
        assert_eq!(*r.find(Method::Get, "/users").unwrap().value, 2);
        assert!(r.find(Method::Get, "/nope").is_none());
    }

    #[test]
    fn param_route() {
        let mut r = Router::new();
        r.insert(Method::Get, "/users/:id", 1);
        r.insert(Method::Get, "/users/:id/posts/:post_id", 2);
        let m = r.find(Method::Get, "/users/42").unwrap();
        assert_eq!(*m.value, 1);
        assert_eq!(m.params.get("/users/42", "id"), Some("42"));

        let m = r.find(Method::Get, "/users/42/posts/7").unwrap();
        assert_eq!(*m.value, 2);
        let path = "/users/42/posts/7";
        assert_eq!(m.params.get(path, "id"), Some("42"));
        assert_eq!(m.params.get(path, "post_id"), Some("7"));
    }

    #[test]
    fn static_beats_param() {
        let mut r = Router::new();
        r.insert(Method::Get, "/users/:id", 1);
        r.insert(Method::Get, "/users/me", 2);
        assert_eq!(*r.find(Method::Get, "/users/me").unwrap().value, 2);
        assert_eq!(*r.find(Method::Get, "/users/42").unwrap().value, 1);
    }

    #[test]
    fn wildcard_route() {
        let mut r = Router::new();
        r.insert(Method::Get, "/static/*", 1);
        let path = "/static/css/app.css";
        let m = r.find(Method::Get, path).unwrap();
        assert_eq!(*m.value, 1);
        assert_eq!(m.params.get(path, "*"), Some("css/app.css"));
    }

    #[test]
    fn method_isolation() {
        let mut r = Router::new();
        r.insert(Method::Get, "/users", 1);
        r.insert(Method::Post, "/users", 2);
        assert_eq!(*r.find(Method::Get, "/users").unwrap().value, 1);
        assert_eq!(*r.find(Method::Post, "/users").unwrap().value, 2);
        assert!(r.find(Method::Delete, "/users").is_none());
    }

    #[test]
    fn backtracking_static_to_param() {
        let mut r = Router::new();
        r.insert(Method::Get, "/a/:x/c", 1);
        r.insert(Method::Get, "/a/b/:y", 2);
        // "/a/b/c" could match either; the first should backtrack to the
        // second when the first path doesn't have a deeper match.
        let m = r.find(Method::Get, "/a/b/d").unwrap();
        assert_eq!(*m.value, 2);
        assert_eq!(m.params.get("/a/b/d", "y"), Some("d"));
    }
}
