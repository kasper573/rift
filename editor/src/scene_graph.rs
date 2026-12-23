use engine::systems::area::group::CHILDREN;

/// The pointer of the module a pointer into a file is within: an entry of a `modules` or a
/// `scripts` list, or a node of a scene graph.
pub fn module_pointer(pointer: &str) -> Option<String> {
    for list in ["/modules/", "/scripts/"] {
        if let Some(rest) = pointer.strip_prefix(list) {
            let index = rest.split('/').next()?;
            index.parse::<usize>().ok()?;
            return Some(format!("{list}{index}"));
        }
    }
    let node = node_pointer(pointer);
    (!node.is_empty()).then_some(node)
}

/// The pointer of the scene node a pointer into the file a scene is kept in is within, through its
/// groups: an area's scene is its whole file, and a saved group's what its file has inside.
pub(crate) fn node_pointer(pointer: &str) -> String {
    let segments: Vec<&str> = pointer.split('/').skip(1).collect();
    let mut node = String::new();
    let mut at = usize::from(is_inside(pointer));
    while let Some(index) = segments.get(at).filter(|s| s.parse::<usize>().is_ok()) {
        node.push('/');
        node.push_str(index);
        if segments.get(at + 1) != Some(&"children")
            || segments
                .get(at + 2)
                .is_none_or(|s| s.parse::<usize>().is_err())
        {
            break;
        }
        node.push_str("/children");
        at += 2;
    }
    node
}

/// The pointer into the file a scene is kept in of the scene node `pointer` is within.
pub(crate) fn written_node(pointer: &str) -> String {
    let node = node_pointer(pointer);
    if is_inside(pointer) && !node.is_empty() {
        format!("{CHILDREN}{node}")
    } else {
        node
    }
}

fn is_inside(pointer: &str) -> bool {
    let inside = pointer.strip_prefix(CHILDREN);
    inside.is_some_and(|inside| inside.starts_with('/'))
}
