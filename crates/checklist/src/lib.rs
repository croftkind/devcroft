use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
};

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// Task-list markers in reading order, including the source range and checked state.
pub fn checklist_items(source: &str) -> Vec<(Range<usize>, bool)> {
    let mut body = Vec::new();
    #[derive(Default)]
    struct Footnote {
        items: Vec<(Range<usize>, bool)>,
        references: Vec<String>,
    }

    let mut footnotes = HashMap::<String, Footnote>::new();
    let mut references = VecDeque::new();
    let mut footnote_stack = Vec::new();
    let options = Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_TABLES
        | Options::ENABLE_GFM
        | Options::ENABLE_STRIKETHROUGH;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::FootnoteDefinition(label)) => {
                footnote_stack.push(label.to_lowercase());
            }
            Event::End(TagEnd::FootnoteDefinition) => {
                footnote_stack.pop();
            }
            Event::FootnoteReference(label) => {
                let label = label.to_lowercase();
                if let Some(parent) = footnote_stack.last() {
                    footnotes
                        .entry(parent.clone())
                        .or_default()
                        .references
                        .push(label);
                } else {
                    references.push_back(label);
                }
            }
            Event::TaskListMarker(checked) => {
                if let Some(label) = footnote_stack.last() {
                    footnotes
                        .entry(label.clone())
                        .or_default()
                        .items
                        .push((range, checked));
                } else {
                    body.push((range, checked));
                }
            }
            _ => {}
        }
    }
    // TextView puts referenced footnotes after the body in order of first reference.
    while let Some(label) = references.pop_front() {
        if let Some(footnote) = footnotes.remove(&label) {
            body.extend(footnote.items);
            references.extend(footnote.references);
        }
    }
    body
}

#[cfg(test)]
mod tests {
    use super::checklist_items;

    #[test]
    fn orders_nested_footnotes_after_body_references_and_ignores_cycles() {
        let source = "See [^A] and [^b].\n\n[^a]: See [^c].\n\n[^c]:\n    - [x] Third [^a]\n\n[^b]:\n    - [ ] Second\n\n- [x] First\n";
        let markers = checklist_items(source);
        let offsets: Vec<_> = markers.iter().map(|(range, _)| range.start).collect();
        assert_eq!(
            offsets,
            [
                source.find("[x] First").unwrap(),
                source.find("[ ] Second").unwrap(),
                source.find("[x] Third").unwrap()
            ]
        );
        assert_eq!(markers.iter().filter(|(_, checked)| *checked).count(), 2);
    }
}
