//! Link: mirror explicitly selected skills from `~/.agents/skills` into
//! other skills folders that lack them, for one checkout. Unlinked skills
//! present in a checkout (such as media recipes) are never bulk-added, and
//! `~/.agents/skills` is never populated from `~/.claude/skills` or a checkout.
//! Links that lead nowhere, and folders of their own, are left as they are.

use ahjo_harness_contract::commands::Linked;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

use super::skills::{self, FOLDERS, Link};
use super::{Home, sync};

/// Mirrors skills of the checkout `shown` that are already linked in
/// `~/.agents/skills` into other folders missing them. Never bulk-links
/// unlinked checkout skills or writes into `~/.agents/skills`.
pub fn link(home: &Home, shown: &str) -> Result<Vec<Linked>> {
    let checkout = sync::checkout(home, shown)?;
    let agents_index = FOLDERS
        .iter()
        .position(|(id, _)| *id == "agents")
        .expect("agents folder in FOLDERS");
    let mut made = vec![];
    for skill in skills::scan(home) {
        let Some(source) = skill.source.as_deref().filter(|s| s.starts_with(&checkout)) else {
            continue;
        };
        if skill.links[agents_index] != Link::Linked {
            continue;
        }
        for (index, (_, relative)) in FOLDERS.iter().enumerate() {
            if index == agents_index || skill.links[index] != Link::Missing {
                continue;
            }
            let folder = skills::folder(home, relative);
            std::fs::create_dir_all(&folder)
                .with_context(|| format!("making {}", home.show(&folder)))?;
            let at = folder.join(&skill.name);
            symlink(source, &at).with_context(|| format!("linking {}", home.show(&at)))?;
            made.push(Linked {
                skill: skill.name.clone(),
                folder: home.show(&folder),
            });
        }
    }
    Ok(made)
}

#[cfg(unix)]
fn symlink(source: &Path, at: &PathBuf) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, at)
}

#[cfg(windows)]
fn symlink(source: &Path, at: &PathBuf) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(source, at)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn mirrors_only_agents_selected_skills_and_never_bulk_adds_unlinked_checkout_skills() {
        let dir = std::env::temp_dir().join(format!("ahjo-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let media_gen = dir.join("media-gen");
        let other = dir.join("other");
        for (repo, skill) in [
            (&media_gen, "media-gen"),
            (&media_gen, "unwanted-recipe"),
            (&media_gen, "claude-only"),
            (&other, "theirs"),
        ] {
            std::fs::create_dir_all(repo.join(".git")).unwrap();
            std::fs::create_dir_all(repo.join("skills").join(skill)).unwrap();
            std::fs::write(
                repo.join("skills").join(skill).join("SKILL.md"),
                "---\n---\n",
            )
            .unwrap();
        }
        std::fs::create_dir_all(dir.join(".claude/skills")).unwrap();
        std::fs::create_dir_all(dir.join(".agents/skills")).unwrap();
        // `media-gen` is explicitly selected in ~/.agents/skills, missing from ~/.claude/skills.
        // `claude-only` is only in ~/.claude/skills (must not be promoted to ~/.agents/skills).
        // `unwanted-recipe` is in media-gen/skills/ but unlinked everywhere (must stay unlinked).
        // `theirs` belongs to another checkout.
        std::os::unix::fs::symlink(
            media_gen.join("skills/media-gen"),
            dir.join(".agents/skills/media-gen"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            media_gen.join("skills/claude-only"),
            dir.join(".claude/skills/claude-only"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            other.join("skills/theirs"),
            dir.join(".claude/skills/theirs"),
        )
        .unwrap();
        // A link that leads nowhere stays as it is.
        std::os::unix::fs::symlink(dir.join("gone"), dir.join(".agents/skills/gone")).unwrap();
        let home = Home {
            dir: dir.clone(),
            path: vec![],
        };
        let shown = home.show(&media_gen);
        let made = link(&home, &shown).unwrap();
        let pairs: Vec<(&str, &str)> = made
            .iter()
            .map(|l| (l.skill.as_str(), l.folder.as_str()))
            .collect();
        assert_eq!(pairs, vec![("media-gen", "~/.claude/skills")]);
        assert_eq!(
            std::fs::read_link(dir.join(".claude/skills/media-gen")).unwrap(),
            media_gen.join("skills/media-gen").canonicalize().unwrap()
        );
        assert!(!dir.join(".claude/skills/unwanted-recipe").exists());
        assert!(!dir.join(".agents/skills/unwanted-recipe").exists());
        assert!(!dir.join(".agents/skills/claude-only").exists());
        assert!(!dir.join(".agents/skills/theirs").exists());
        assert!(dir.join(".agents/skills/gone").symlink_metadata().is_ok());
        // Done once, there is nothing left to link.
        assert!(link(&home, &shown).unwrap().is_empty());
        assert!(link(&home, "~/not-a-checkout").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
