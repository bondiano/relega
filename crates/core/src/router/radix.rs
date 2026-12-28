//! Zero-`unsafe`, `no_std + alloc` radix trees for O(key-len) prefix dispatch and
//! parameterized path routing (`/users/{id}/orders/{oid}`, `/static/*rest`).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::error::Error;
use core::fmt;
use core::mem;
use core::str::FromStr;

/// Error returned when inserting an invalid route pattern into [`PathRouter`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathPatternError {
    /// Pattern contains an empty parameter segment such as `/{}`.
    EmptyParamName,
    /// Catch-all wildcard segment (`*rest` or `{*rest}`) appeared before the end of the pattern.
    WildcardNotTerminal,
    /// Two parameters in the same route pattern share the same name.
    DuplicateParamName(String),
}

impl fmt::Display for PathPatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyParamName => f.write_str("route parameter name must not be empty"),
            Self::WildcardNotTerminal => {
                f.write_str("wildcard catch-all segment must be the final segment")
            }
            Self::DuplicateParamName(name) => {
                write!(f, "duplicate route parameter name `{name}`")
            }
        }
    }
}

impl Error for PathPatternError {}

/// Extracted parameter captures from a [`PathRouter`] match.
///
/// Static routes produce an empty `PathParams` with zero heap allocations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathParams {
    entries: Vec<(Box<str>, Box<str>)>,
}

impl PathParams {
    /// Create an empty parameter set (zero heap allocations).
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Look up a captured parameter by name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k.as_ref() == name)
            .map(|(_, v)| v.as_ref())
    }

    /// Look up and parse a captured parameter using [`FromStr`].
    pub fn parse<T: FromStr>(&self, name: &str) -> Option<Result<T, T::Err>> {
        self.get(name).map(str::parse)
    }

    /// Number of captured parameters.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when no parameters were captured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterate over captured `(name, value)` pairs in path order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().map(|(k, v)| (k.as_ref(), v.as_ref()))
    }
}

// ---------------------------------------------------------------------------
// 1. Compressed byte radix trie for longest-prefix matching (`PrefixTree`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct PrefixNode<V> {
    edge: Box<[u8]>,
    value: Option<V>,
    children: Vec<Self>,
}

impl<V> PrefixNode<V> {
    fn new(edge: &[u8], value: Option<V>) -> Self {
        Self {
            edge: Box::from(edge),
            value,
            children: Vec::new(),
        }
    }

    #[inline]
    fn find_child_idx(&self, first_byte: u8) -> Result<usize, usize> {
        if self.children.len() <= 8 {
            for (idx, child) in self.children.iter().enumerate() {
                match child.edge[0].cmp(&first_byte) {
                    Ordering::Equal => return Ok(idx),
                    Ordering::Greater => return Err(idx),
                    Ordering::Less => {}
                }
            }
            Err(self.children.len())
        } else {
            self.children
                .binary_search_by_key(&first_byte, |child| child.edge[0])
        }
    }
}

/// Compressed UTF-8 prefix radix trie supporting zero-allocation longest-prefix lookup.
///
/// Ideal for callback-data prefix tables (`"order:pay:"`, `"cart:add:"`) and protocol
/// namespace routing.
#[derive(Clone, Debug)]
pub struct PrefixTree<V> {
    root: PrefixNode<V>,
    len: usize,
}

impl<V> Default for PrefixTree<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> PrefixTree<V> {
    /// Create an empty prefix trie.
    #[must_use]
    pub fn new() -> Self {
        Self {
            root: PrefixNode::new(&[], None),
            len: 0,
        }
    }

    /// Number of stored prefixes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// True when no prefixes have been inserted.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Insert `prefix -> value`, returning any previously registered value for the exact prefix.
    pub fn insert(&mut self, prefix: &str, value: V) -> Option<V> {
        let old = insert_prefix_node(&mut self.root, prefix.as_bytes(), value);
        if old.is_none() {
            self.len += 1;
        }
        old
    }

    /// Find the longest registered prefix matching `input`, returning `(&value, remaining_suffix)`.
    ///
    /// Executes in `O(input.len())` time with zero heap allocations.
    #[inline]
    #[must_use]
    pub fn match_prefix<'a>(&self, input: &'a str) -> Option<(&V, &'a str)> {
        let bytes = input.as_bytes();
        let mut node = &self.root;
        let mut pos = 0_usize;
        let mut best: Option<(&V, usize)> = node.value.as_ref().map(|v| (v, 0));

        while pos < bytes.len() {
            let Ok(idx) = node.find_child_idx(bytes[pos]) else {
                break;
            };
            let child = &node.children[idx];
            if !bytes[pos..].starts_with(&child.edge) {
                break;
            }
            pos += child.edge.len();
            node = child;
            if let Some(val) = &node.value {
                best = Some((val, pos));
            }
        }

        // Every inserted prefix was a valid UTF-8 `&str`, so `matched_len` is always a UTF-8 boundary.
        best.map(|(val, matched_len)| (val, &input[matched_len..]))
    }

    /// Look up an exact registered prefix.
    #[inline]
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&V> {
        let bytes = key.as_bytes();
        let mut node = &self.root;
        let mut pos = 0_usize;
        while pos < bytes.len() {
            let Ok(idx) = node.find_child_idx(bytes[pos]) else {
                return None;
            };
            let child = &node.children[idx];
            if !bytes[pos..].starts_with(&child.edge) {
                return None;
            }
            pos += child.edge.len();
            node = child;
        }
        node.value.as_ref()
    }
}

fn common_prefix_len(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count()
}

fn insert_prefix_node<V>(node: &mut PrefixNode<V>, key: &[u8], value: V) -> Option<V> {
    if key.is_empty() {
        return node.value.replace(value);
    }
    match node.find_child_idx(key[0]) {
        Err(insert_pos) => {
            node.children
                .insert(insert_pos, PrefixNode::new(key, Some(value)));
            None
        }
        Ok(idx) => {
            let child = &mut node.children[idx];
            let lcp = common_prefix_len(&child.edge, key);
            if lcp == child.edge.len() {
                if lcp == key.len() {
                    child.value.replace(value)
                } else {
                    insert_prefix_node(child, &key[lcp..], value)
                }
            } else {
                // Split existing child at `lcp`.
                let mut old_child = mem::replace(child, PrefixNode::new(&child.edge[..lcp], None));
                old_child.edge = Box::from(&old_child.edge[lcp..]);
                let split = &mut node.children[idx];
                if lcp == key.len() {
                    split.value = Some(value);
                    split.children.push(old_child);
                } else {
                    let new_leaf = PrefixNode::new(&key[lcp..], Some(value));
                    if old_child.edge[0] < new_leaf.edge[0] {
                        split.children.push(old_child);
                        split.children.push(new_leaf);
                    } else {
                        split.children.push(new_leaf);
                        split.children.push(old_child);
                    }
                }
                None
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Parameterized URL / hierarchical segment radix tree (`PathRouter`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct LeafEntry<V> {
    value: V,
    param_names: Box<[Box<str>]>,
}

#[derive(Clone, Debug)]
struct PathNode<V> {
    value: Option<LeafEntry<V>>,
    /// Sorted by static segment key for O(log k) / small-linear lookup.
    static_children: Vec<(Box<str>, Self)>,
    /// Single-segment `{param}` child.
    param_child: Option<Box<Self>>,
    /// Catch-all terminal `*wildcard` / `{*wildcard}` leaf.
    wildcard_leaf: Option<LeafEntry<V>>,
}

impl<V> Default for PathNode<V> {
    fn default() -> Self {
        Self {
            value: None,
            static_children: Vec::new(),
            param_child: None,
            wildcard_leaf: None,
        }
    }
}

impl<V> PathNode<V> {
    #[inline]
    fn find_static(&self, seg: &str) -> Result<usize, usize> {
        if self.static_children.len() <= 8 {
            for (idx, (k, _)) in self.static_children.iter().enumerate() {
                match k.as_ref().cmp(seg) {
                    Ordering::Equal => return Ok(idx),
                    Ordering::Greater => return Err(idx),
                    Ordering::Less => {}
                }
            }
            Err(self.static_children.len())
        } else {
            self.static_children
                .binary_search_by(|(k, _)| k.as_ref().cmp(seg))
        }
    }
}

/// Zero-`unsafe` parameterized path router supporting static segments, `{param}` captures,
/// and terminal `*rest` / `{*rest}` catch-all wildcards with static-before-param backtracking.
///
/// # Examples
/// ```
/// use relega_core::router::PathRouter;
///
/// let mut router = PathRouter::new();
/// router.insert("/users/me", "self").unwrap();
/// router.insert("/users/{id}/orders/{oid}", "order").unwrap();
/// router.insert("/static/*path", "asset").unwrap();
///
/// let (val, params) = router.match_path("/users/42/orders/99").unwrap();
/// assert_eq!(*val, "order");
/// assert_eq!(params.get("id"), Some("42"));
/// assert_eq!(params.get("oid"), Some("99"));
/// ```
#[derive(Clone, Debug)]
pub struct PathRouter<V> {
    root: PathNode<V>,
    len: usize,
}

impl<V> Default for PathRouter<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> PathRouter<V> {
    /// Create an empty path router.
    #[must_use]
    pub fn new() -> Self {
        Self {
            root: PathNode::default(),
            len: 0,
        }
    }

    /// Number of registered route patterns.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// True when no route patterns have been inserted.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Insert a route pattern such as `"/users/{id}/orders/{oid}"` or `"/files/*path"`.
    ///
    /// Returns any previously registered value for the exact same route structure.
    ///
    /// # Errors
    /// Returns [`PathPatternError`] if a parameter name is empty, duplicated within the
    /// pattern, or a wildcard segment appears before the end of the pattern.
    pub fn insert(&mut self, pattern: &str, value: V) -> Result<Option<V>, PathPatternError> {
        let trimmed = pattern.strip_prefix('/').unwrap_or(pattern);
        if trimmed.is_empty() {
            let old = self
                .root
                .value
                .replace(LeafEntry {
                    value,
                    param_names: Box::from([]),
                })
                .map(|entry| entry.value);
            if old.is_none() {
                self.len += 1;
            }
            return Ok(old);
        }

        let segments: Vec<&str> = trimmed.split('/').collect();
        let mut param_names: Vec<Box<str>> = Vec::new();
        let mut parsed_segs: Vec<PatternSeg<'_>> = Vec::with_capacity(segments.len());

        for (idx, seg) in segments.iter().enumerate() {
            let is_last = idx + 1 == segments.len();
            if let Some(inner) = seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                if let Some(wild) = inner.strip_prefix('*') {
                    if !is_last {
                        return Err(PathPatternError::WildcardNotTerminal);
                    }
                    if wild.is_empty() {
                        return Err(PathPatternError::EmptyParamName);
                    }
                    push_unique_param(&mut param_names, wild)?;
                    parsed_segs.push(PatternSeg::Wildcard);
                } else {
                    if inner.is_empty() {
                        return Err(PathPatternError::EmptyParamName);
                    }
                    push_unique_param(&mut param_names, inner)?;
                    parsed_segs.push(PatternSeg::Param);
                }
            } else if let Some(wild) = seg.strip_prefix('*') {
                if !is_last {
                    return Err(PathPatternError::WildcardNotTerminal);
                }
                if wild.is_empty() {
                    return Err(PathPatternError::EmptyParamName);
                }
                push_unique_param(&mut param_names, wild)?;
                parsed_segs.push(PatternSeg::Wildcard);
            } else {
                parsed_segs.push(PatternSeg::Static(seg));
            }
        }

        let mut node = &mut self.root;
        let mut is_wildcard = false;
        for seg in parsed_segs {
            match seg {
                PatternSeg::Static(lit) => match node.find_static(lit) {
                    Ok(i) => node = &mut node.static_children[i].1,
                    Err(i) => {
                        node.static_children
                            .insert(i, (Box::from(lit), PathNode::default()));
                        node = &mut node.static_children[i].1;
                    }
                },
                PatternSeg::Param => {
                    node = node
                        .param_child
                        .get_or_insert_with(|| Box::new(PathNode::default()));
                }
                PatternSeg::Wildcard => {
                    is_wildcard = true;
                }
            }
        }

        let entry = LeafEntry {
            value,
            param_names: param_names.into_boxed_slice(),
        };
        let old = if is_wildcard {
            node.wildcard_leaf.replace(entry).map(|e| e.value)
        } else {
            node.value.replace(entry).map(|e| e.value)
        };
        if old.is_none() {
            self.len += 1;
        }
        Ok(old)
    }

    /// Match `path` against registered patterns and return `(&value, PathParams)`.
    ///
    /// Precedence at every segment is `static > {param} > *wildcard` with backtracking.
    /// Static matches allocate zero bytes on the heap.
    #[inline]
    #[must_use]
    pub fn match_path(&self, path: &str) -> Option<(&V, PathParams)> {
        let mut captures = CaptureStack::new();
        let leaf = self.match_path_raw(path, &mut captures)?;
        if leaf.param_names.is_empty() {
            return Some((&leaf.value, PathParams::empty()));
        }
        let mut entries = Vec::with_capacity(leaf.param_names.len());
        for (idx, name) in leaf.param_names.iter().enumerate() {
            let val = captures.get(idx).unwrap_or("");
            entries.push((name.clone(), Box::from(val)));
        }
        Some((&leaf.value, PathParams { entries }))
    }

    /// Zero-allocation match filling a caller-provided slice buffer of `(&param_name, &captured_value)`.
    #[inline]
    pub fn match_path_into<'a, 'b>(
        &'a self,
        path: &'b str,
        out_params: &mut Vec<(&'a str, &'b str)>,
    ) -> Option<&'a V> {
        out_params.clear();
        let mut captures = CaptureStack::new();
        let leaf = self.match_path_raw(path, &mut captures)?;
        for (idx, name) in leaf.param_names.iter().enumerate() {
            out_params.push((name.as_ref(), captures.get(idx).unwrap_or("")));
        }
        Some(&leaf.value)
    }

    fn match_path_raw<'a, 'b>(
        &'a self,
        path: &'b str,
        captures: &mut CaptureStack<'b>,
    ) -> Option<&'a LeafEntry<V>> {
        let trimmed = path.strip_prefix('/').unwrap_or(path);
        if trimmed.is_empty() {
            return self.root.value.as_ref();
        }
        match_node(&self.root, trimmed, captures)
    }
}

enum PatternSeg<'a> {
    Static(&'a str),
    Param,
    Wildcard,
}

fn push_unique_param(names: &mut Vec<Box<str>>, name: &str) -> Result<(), PathPatternError> {
    if names.iter().any(|existing| existing.as_ref() == name) {
        return Err(PathPatternError::DuplicateParamName(String::from(name)));
    }
    names.push(Box::from(name));
    Ok(())
}

/// Inline stack buffer holding up to 8 captured `&str` slices during matching without allocation.
struct CaptureStack<'a> {
    inline: [&'a str; 8],
    len: usize,
    overflow: Vec<&'a str>,
}

impl<'a> CaptureStack<'a> {
    #[inline]
    const fn new() -> Self {
        Self {
            inline: [""; 8],
            len: 0,
            overflow: Vec::new(),
        }
    }

    #[inline]
    fn push(&mut self, val: &'a str) {
        if self.len < self.inline.len() {
            self.inline[self.len] = val;
        } else {
            self.overflow.push(val);
        }
        self.len += 1;
    }

    #[inline]
    fn pop(&mut self) {
        if self.len > self.inline.len() {
            let _ = self.overflow.pop();
        }
        self.len = self.len.saturating_sub(1);
    }

    #[inline]
    fn get(&self, idx: usize) -> Option<&'a str> {
        if idx < self.len {
            if idx < self.inline.len() {
                Some(self.inline[idx])
            } else {
                self.overflow.get(idx - self.inline.len()).copied()
            }
        } else {
            None
        }
    }
}

fn match_node<'a, 'b, V>(
    node: &'a PathNode<V>,
    remaining: &'b str,
    captures: &mut CaptureStack<'b>,
) -> Option<&'a LeafEntry<V>> {
    let (seg, rest_opt) = match remaining.find('/') {
        Some(slash) => (&remaining[..slash], Some(&remaining[slash + 1..])),
        None => (remaining, None),
    };

    // 1. Static segment first.
    if let Ok(idx) = node.find_static(seg) {
        let child = &node.static_children[idx].1;
        let hit = match rest_opt {
            Some(rest) => match_node(child, rest, captures),
            None => child.value.as_ref(),
        };
        if hit.is_some() {
            return hit;
        }
    }

    // 2. Single-segment `{param}` (must be non-empty).
    if !seg.is_empty()
        && let Some(param_node) = &node.param_child
    {
        captures.push(seg);
        let hit = match rest_opt {
            Some(rest) => match_node(param_node, rest, captures),
            None => param_node.value.as_ref(),
        };
        if hit.is_some() {
            return hit;
        }
        captures.pop();
    }

    // 3. Catch-all `*wildcard` consumes the entire remaining tail.
    if let Some(wild) = &node.wildcard_leaf {
        captures.push(remaining);
        return Some(wild);
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_tree_matches_longest_prefix_and_splits_edges_cleanly() {
        let mut tree = PrefixTree::new();
        assert!(tree.is_empty());
        assert_eq!(tree.insert("order:", 1), None);
        assert_eq!(tree.insert("order:pay:", 2), None);
        assert_eq!(tree.insert("order:cancel:", 3), None);
        assert_eq!(tree.insert("org:", 4), None);
        assert_eq!(tree.insert("cart:add:", 5), None);
        assert_eq!(tree.len(), 5);

        assert_eq!(tree.match_prefix("order:pay:42"), Some((&2, "42")));
        assert_eq!(tree.match_prefix("order:cancel:99"), Some((&3, "99")));
        assert_eq!(tree.match_prefix("order:view:7"), Some((&1, "view:7")));
        assert_eq!(tree.match_prefix("org:acme"), Some((&4, "acme")));
        assert_eq!(tree.match_prefix("cart:add:sku"), Some((&5, "sku")));
        assert_eq!(tree.match_prefix("ord"), None);
        assert_eq!(tree.match_prefix("unknown"), None);

        // Exact lookup vs prefix lookup.
        assert_eq!(tree.get("order:pay:"), Some(&2));
        assert_eq!(tree.get("order:pay:42"), None);

        // Replacement preserves len.
        assert_eq!(tree.insert("order:pay:", 20), Some(2));
        assert_eq!(tree.len(), 5);
        assert_eq!(tree.match_prefix("order:pay:42"), Some((&20, "42")));
    }

    #[test]
    fn path_router_handles_static_params_wildcards_and_backtracking() {
        let mut router = PathRouter::new();
        router.insert("/", "root").expect("root");
        router.insert("/users/me", "me").expect("me");
        router
            .insert("/users/me/settings", "me_settings")
            .expect("me_settings");
        router
            .insert("/users/{id}/orders/{oid}", "user_order")
            .expect("user_order");
        router
            .insert("/users/{user_id}/profile", "user_profile")
            .expect("user_profile");
        router
            .insert("/static/*filepath", "static_file")
            .expect("static");

        // Root & static precedence.
        assert_eq!(router.match_path("/"), Some((&"root", PathParams::empty())));
        assert_eq!(
            router.match_path("/users/me"),
            Some((&"me", PathParams::empty()))
        );
        assert_eq!(
            router.match_path("/users/me/settings"),
            Some((&"me_settings", PathParams::empty()))
        );

        // Backtracking: "/users/me" is a static prefix, but "/users/me/orders/7" must backtrack
        // into "/users/{id}/orders/{oid}" with id = "me", oid = "7"!
        let (val, params) = router
            .match_path("/users/me/orders/7")
            .expect("backtrack hit");
        assert_eq!(*val, "user_order");
        assert_eq!(params.get("id"), Some("me"));
        assert_eq!(params.parse::<u64>("oid"), Some(Ok(7)));

        // Distinct param names at the same depth coexist cleanly.
        let (val, params) = router
            .match_path("/users/alice/profile")
            .expect("profile hit");
        assert_eq!(*val, "user_profile");
        assert_eq!(params.get("user_id"), Some("alice"));

        // Wildcard catch-all captures multi-segment tail.
        let (val, params) = router
            .match_path("/static/js/app/main.js")
            .expect("wildcard hit");
        assert_eq!(*val, "static_file");
        assert_eq!(params.get("filepath"), Some("js/app/main.js"));

        // Miss cases.
        assert_eq!(router.match_path("/users"), None);
        assert_eq!(router.match_path("/users//profile"), None);
        assert_eq!(router.match_path("/unknown/path"), None);
    }

    #[test]
    fn path_router_rejects_malformed_patterns() {
        let mut router: PathRouter<()> = PathRouter::new();
        assert_eq!(
            router.insert("/users/{}", ()),
            Err(PathPatternError::EmptyParamName)
        );
        assert_eq!(
            router.insert("/files/*rest/more", ()),
            Err(PathPatternError::WildcardNotTerminal)
        );
        assert_eq!(
            router.insert("/a/{id}/b/{id}", ()),
            Err(PathPatternError::DuplicateParamName(String::from("id")))
        );
    }
}
