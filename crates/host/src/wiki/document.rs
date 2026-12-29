use std::collections::BTreeSet;

use devcroft_protocol::v1::{WikiDraft, WikiEntry, WikiEntrySummary};
use pulldown_cmark::{Event, Parser, Tag};
use sha2::{Digest, Sha256};
use yaml_rust2::{Yaml, YamlEmitter, YamlLoader};

use crate::error::HostError;

use super::validate_slug;

pub(super) const MAX_SOURCE_BYTES: usize = 512 * 1024;

pub(super) fn content_hash(source: &[u8]) -> String {
    format!("{:x}", Sha256::digest(source))
}

pub(super) fn split_frontmatter(source: &str) -> (&str, &str, &str) {
    let mut lines = source.split_inclusive('\n');
    let Some(first) = lines
        .next()
        .filter(|line| line.trim_end_matches(['\r', '\n']) == "---")
    else {
        return ("", "", source);
    };
    let mut offset = first.len();
    for line in lines {
        if matches!(line.trim_end_matches(['\r', '\n']), "---" | "...") {
            return (
                &source[..offset + line.len()],
                &source[first.len()..offset],
                &source[offset + line.len()..],
            );
        }
        offset += line.len();
    }
    ("", "", source)
}

fn yaml_mapping(source: &str) -> Option<Yaml> {
    let docs = YamlLoader::load_from_str(source).ok()?;
    docs.into_iter()
        .next()
        .filter(|doc| doc.as_hash().is_some())
}

fn normalize_tags(tags: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    tags.into_iter()
        .map(|tag| tag.trim().to_owned())
        .filter(|tag| !tag.is_empty() && seen.insert(tag.to_lowercase()))
        .collect()
}

pub(super) fn inspect(slug: &str, source: String) -> WikiEntry {
    let (_, yaml, markdown) = split_frontmatter(&source);
    let metadata = yaml_mapping(yaml).unwrap_or(Yaml::BadValue);
    let title = metadata["title"]
        .as_str()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| slug.rsplit('/').next().unwrap_or(slug));
    let tags = normalize_tags(
        metadata["tags"]
            .as_vec()
            .into_iter()
            .flatten()
            .filter_map(Yaml::as_str)
            .map(str::to_owned),
    );
    WikiEntry {
        summary: Some(WikiEntrySummary {
            slug: slug.to_owned(),
            title: title.to_owned(),
            tags,
        }),
        markdown: markdown.to_owned(),
        content_sha256: content_hash(source.as_bytes()),
        source,
        backlinks: Vec::new(),
    }
}

pub(super) fn compose(
    slug: &str,
    source: String,
    draft: WikiDraft,
) -> Result<WikiEntry, HostError> {
    let original = inspect(slug, source);
    let summary = original.summary.as_ref().expect("inspected entry summary");
    let tags = normalize_tags(draft.tags);
    let title = draft.title.trim();
    let (prefix, yaml, _) = split_frontmatter(&original.source);
    let source = if title == summary.title && tags == summary.tags {
        if !prefix.is_empty() && !prefix.ends_with('\n') && !draft.markdown.is_empty() {
            format!("{prefix}\n{}", draft.markdown)
        } else {
            format!("{prefix}{}", draft.markdown)
        }
    } else {
        let mut metadata = if yaml.trim().is_empty() {
            Default::default()
        } else {
            yaml_mapping(yaml).and_then(|doc| doc.into_hash()).ok_or_else(|| {
                HostError::InvalidArgument("Edit this entry's frontmatter in Raw Markdown because it is not a YAML mapping.".into())
            })?
        };
        if !title.is_empty() {
            metadata.insert(Yaml::String("title".into()), Yaml::String(title.to_owned()));
        } else {
            metadata.remove(&Yaml::String("title".into()));
        }
        if tags.is_empty() {
            metadata.remove(&Yaml::String("tags".into()));
        } else {
            metadata.insert(
                Yaml::String("tags".into()),
                Yaml::Array(tags.into_iter().map(Yaml::String).collect()),
            );
        }
        if metadata.is_empty() {
            draft.markdown
        } else {
            let mut frontmatter = String::new();
            YamlEmitter::new(&mut frontmatter)
                .dump(&Yaml::Hash(metadata))
                .map_err(|error| {
                    HostError::Internal(anyhow::anyhow!("encode wiki frontmatter: {error}"))
                })?;
            format!("{frontmatter}\n---\n{}", draft.markdown)
        }
    };
    validate_source(&source)?;
    Ok(inspect(slug, source))
}

pub(super) fn validate_source(source: &str) -> Result<(), HostError> {
    if source.len() > MAX_SOURCE_BYTES || source.contains('\0') {
        return Err(HostError::InvalidArgument(
            "Wiki entries must be UTF-8 Markdown up to 512 KiB without NUL characters.".into(),
        ));
    }
    Ok(())
}

pub(super) fn links(markdown: &str) -> BTreeSet<String> {
    fn wiki_links(text: &str, links: &mut BTreeSet<String>) {
        let mut rest = text;
        while let Some((_, after_open)) = rest.split_once("[[") {
            let Some((slug, after_close)) = after_open.split_once("]]") else {
                break;
            };
            if validate_slug(slug).is_ok() {
                links.insert(slug.to_owned());
            }
            rest = after_close;
        }
    }

    let mut result = BTreeSet::new();
    let mut pending_text = String::new();
    let mut literal_block = false;
    for event in Parser::new(markdown) {
        match event {
            Event::Text(text) if !literal_block => pending_text.push_str(&text),
            other => {
                wiki_links(&pending_text, &mut result);
                pending_text.clear();
                match other {
                    Event::Start(Tag::CodeBlock(_)) => literal_block = true,
                    Event::End(pulldown_cmark::TagEnd::CodeBlock) => literal_block = false,
                    Event::Start(Tag::Link { dest_url, .. }) => {
                        if let Some(slug) = dest_url.strip_prefix("devcroft:wiki/")
                            && validate_slug(slug).is_ok()
                        {
                            result.insert(slug.to_owned());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    wiki_links(&pending_text, &mut result);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_edits_round_trip_quoted_scalars_and_nested_fields() {
        let source = "---\ntitle: Old\ncustom:\n  team: [api, ui]\n  enabled: true\n---\nBefore";
        let draft = WikiDraft {
            title: "Guide: #1".into(),
            tags: vec!["true".into(), "TRUE".into(), "123".into()],
            markdown: "After".into(),
        };
        let entry = compose("guide", source.into(), draft.clone()).unwrap();
        let summary = entry.summary.unwrap();
        assert_eq!(summary.title, draft.title);
        assert_eq!(summary.tags, ["true", "123"]);
        let (_, yaml, body) = split_frontmatter(&entry.source);
        let metadata = yaml_mapping(yaml).unwrap();
        assert_eq!(metadata["custom"]["team"][1].as_str(), Some("ui"));
        assert_eq!(metadata["custom"]["enabled"].as_bool(), Some(true));
        assert_eq!(body, "After");
        assert!(matches!(
            compose("guide", "---\n- invalid\n---\n".into(), draft),
            Err(HostError::InvalidArgument(_))
        ));
    }
}
