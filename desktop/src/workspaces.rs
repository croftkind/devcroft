mod session;
mod storage;
mod task;
mod workspace;

pub use session::*;
pub use task::*;
pub use workspace::*;

#[cfg(test)]
mod tests {
    use super::TaskHost;

    #[test]
    fn checklist_updates_nested_items_without_touching_markdown_code() {
        let source = "```md\n- [ ] Example\n```\n\n- [X] Café\n  - [ ] Nested\n";
        assert_eq!(
            TaskHost::set_checklist_item(super::task::TaskSetChecklistItemInput {
                description: source.into(),
                index: 1,
                checked: true
            }),
            source.replace("[ ] Nested", "[x] Nested")
        );
        assert_eq!(
            TaskHost::set_checklist_item(super::task::TaskSetChecklistItemInput {
                description: source.into(),
                index: 2,
                checked: false
            }),
            source
        );
    }

    #[test]
    fn checklist_uses_rendered_footnote_order() {
        let source = "[^a]:\n    - [ ] Alpha\n\n[^b]:\n    - [ ] Beta\n\n[^c]:\n    - [ ] Unused\n\n- [ ] Body\n\nSee [^b] and [^a].\n";
        assert_eq!(
            TaskHost::set_checklist_item(super::task::TaskSetChecklistItemInput {
                description: source.into(),
                index: 0,
                checked: true
            }),
            source.replace("[ ] Body", "[x] Body")
        );
        assert_eq!(
            TaskHost::set_checklist_item(super::task::TaskSetChecklistItemInput {
                description: source.into(),
                index: 1,
                checked: true
            }),
            source.replace("[ ] Beta", "[x] Beta")
        );
        assert_eq!(
            TaskHost::set_checklist_item(super::task::TaskSetChecklistItemInput {
                description: source.into(),
                index: 3,
                checked: true
            }),
            source
        );
    }
}
