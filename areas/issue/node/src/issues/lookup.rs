//! The seam's on-demand side: resolving a written reference, reading one
//! item with its family, and naming an item to an agent. Each reads only
//! when asked (`docs/work.md`, The seam).

use ahjo_issue_contract::issue_ref::{IssueRef, Written};
use anyhow::{Context, Result, bail};
use futures_util::{StreamExt, TryStreamExt};
use std::sync::Arc;
use tokio::task::JoinSet;

use super::config::Project;
use super::item::Item;
use super::poller::Issues;

impl Issues {
    /// The canonical reference for `text` in any written form. A bare Bead
    /// id resolves only when exactly one configured store has its prefix,
    /// and not while the prefix of a store that is there cannot be read.
    pub async fn resolve(&self, text: &str) -> Result<IssueRef> {
        let id = match ahjo_issue_contract::issue_ref::parse(text)? {
            Written::Ref(r) => return Ok(r),
            Written::Bead(id) => id,
        };
        let mut holders = Vec::new();
        for (folder, prefix) in self.prefixes().await {
            let prefix = prefix.with_context(|| format!("placing {id}"))?;
            if id.starts_with(&format!("{prefix}-")) {
                holders.push(folder);
            }
        }
        match holders.as_slice() {
            [folder] => Ok(IssueRef::Bead {
                node: self.0.node.clone(),
                folder: folder.clone(),
                id,
            }),
            // A chat cannot add a project; it can look for the issue meant.
            [] if ahjo_node_kit::mcp::through_connectors() => bail!(
                "no Beads store in this node's [issue] projects has the prefix of {id}; \
                 issue_search finds an issue by its words"
            ),
            [] => bail!(
                "no Beads store in this node's [issue] projects has the prefix of {id}; to read its project, {}",
                super::config::ADDING
            ),
            many => bail!(
                "{id} could be in {}; name its store as bead:{}:<folder>#{id}",
                many.join(" or "),
                self.0.node
            ),
        }
    }

    /// One item with its family. A Bead comes from its store as last read
    /// if unchanged since, else from a read now; an issue is read now.
    pub async fn item(&self, reference: &IssueRef) -> Result<Item> {
        match reference {
            IssueRef::Issue {
                owner,
                repo,
                number,
            } => self.0.gh.item(owner, repo, *number).await,
            IssueRef::Bead { node, folder, id } => {
                if *node != self.0.node {
                    bail!("{reference} is on node {node}; read it there");
                }
                if !self.stores().any(|f| f == folder) {
                    bail!("{folder} is not a Beads project in this node's [issue] projects");
                }
                let (items, _) = self.0.store(folder).await?;
                items
                    .iter()
                    .find(|item| item.id == *id)
                    .cloned()
                    .ok_or_else(|| super::MissingItem(format!("no Bead {id} in {folder}")).into())
            }
        }
    }

    /// The line that names `item` to an agent ([`Item::reference_line`]),
    /// with its store's folder when another configured store shares the
    /// Bead's prefix.
    pub async fn reference_line(&self, item: &Item) -> String {
        let Ok(IssueRef::Bead { folder, id, .. }) =
            ahjo_issue_contract::issue_ref::parse_resolved(&item.reference)
        else {
            return item.reference_line(None);
        };
        let sharing = self
            .prefixes()
            .await
            .into_iter()
            .filter(|(_, prefix)| {
                prefix
                    .as_ref()
                    .is_ok_and(|p| id.starts_with(&format!("{p}-")))
            })
            .count();
        item.reference_line((sharing > 1).then_some(folder.as_str()))
    }

    /// Whether `folder` is one of this node's Beads projects.
    pub(super) fn is_store(&self, folder: &str) -> bool {
        self.stores().any(|f| f == folder)
    }

    fn stores(&self) -> impl Iterator<Item = &String> {
        self.0.config.projects.iter().filter_map(|p| match p {
            Project::Beads(store) => Some(&store.folder),
            Project::GitHub(_) => None,
        })
    }

    /// The stores whose folder is there. A folder that was deleted holds no
    /// issue, so its line left in the config stops nothing (ahjo-q5t8); one
    /// that cannot be looked at is kept, and fails when it is read.
    fn standing_stores(&self) -> impl Iterator<Item = &String> {
        self.stores()
            .filter(|folder| !matches!(std::path::Path::new(folder).try_exists(), Ok(false)))
    }

    /// The prefix of every configured store whose folder is there, asking
    /// bd, all at once, for those not yet known.
    async fn prefixes(&self) -> Vec<(String, Result<String>)> {
        let mut asks = JoinSet::new();
        let mut known = Vec::new();
        for folder in self.standing_stores() {
            match self.0.prefixes.lock().unwrap().get(folder) {
                Some(prefix) => known.push((folder.clone(), Ok(prefix.clone()))),
                None => {
                    let (bd, folder) = (self.0.bd.clone(), folder.clone());
                    asks.spawn(async move {
                        let prefix = bd.prefix(&folder).await;
                        (folder, prefix)
                    });
                }
            }
        }
        let mut learnt = false;
        while let Some(asked) = asks.join_next().await {
            let (folder, prefix) = asked.expect("a prefix ask does not panic");
            if let Ok(prefix) = &prefix {
                learnt = true;
                self.0
                    .prefixes
                    .lock()
                    .unwrap()
                    .insert(folder.clone(), prefix.clone());
            }
            known.push((folder, prefix));
        }
        if learnt {
            self.0.keep_prefixes();
        }
        known
    }

    /// The items `item`'s family names, as their stores were last read and
    /// without their text: enough to name and place each. Nothing is read
    /// for it; a store not read yet leaves its items out.
    pub fn family(&self, item: &Item) -> Vec<Item> {
        let wanted = item.family.members();
        let stores = self.0.read_stores();
        let mut out: Vec<Item> = Vec::new();
        for reference in wanted {
            let found = stores.iter().flat_map(|items| items.iter()).find(|i| {
                i.reference == *reference || (!reference.contains(':') && i.id == *reference)
            });
            if let Some(found) = found
                && !out.iter().any(|o| o.reference == found.reference)
            {
                out.push(Item {
                    body: String::new(),
                    parts: Vec::new(),
                    ..found.clone()
                });
            }
        }
        out
    }

    /// Every Bead of every store on this node whose folder is there, as its
    /// store holds it now.
    pub async fn beads_now(&self) -> Result<Vec<Arc<Vec<Item>>>> {
        let folders: Vec<String> = self.standing_stores().cloned().collect();
        let read = async |folder: String| {
            let read = self.0.store(&folder).await;
            let (items, _) = read.with_context(|| format!("reading the issues of {folder}"))?;
            anyhow::Ok(items)
        };
        let reads = futures_util::stream::iter(folders.into_iter().map(read));
        reads.buffered(4).try_collect().await
    }

    /// How `item` stands by the stores as last read; none for a GitHub
    /// issue, which keeps no such state.
    pub fn standing(
        &self,
        item: &Item,
        live: &ahjo_issue_contract::Live,
    ) -> Option<ahjo_issue_contract::Standing> {
        let reference = ahjo_issue_contract::issue_ref::parse_resolved(&item.reference);
        matches!(reference, Ok(IssueRef::Bead { .. })).then(|| {
            let stores = self.0.read_stores();
            let beads = stores.iter().flat_map(|items| items.iter());
            let label = self.0.config.waits_on_user.as_deref();
            let label = label.unwrap_or(ahjo_issue_contract::WAITS_ON_USER);
            let now = jiff::Timestamp::now();
            ahjo_issue_contract::Board::of(beads, label, live, now).standing(item)
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::config::{Repo, Store};
    use super::super::poller::tests::{Fake, fixture};
    use super::*;

    /// A bd that answers `config get` with the prefix named in the store
    /// folder's `prefix` file, and `list` with the fixture.
    fn bd() -> String {
        format!(
            "case \"$*\" in *config*) echo \"{{\\\"value\\\":\\\"$(cat prefix)\\\"}}\";; *) {};; esac",
            fixture("beads.json")
        )
    }

    fn stores(fake: &Fake, prefixes: &[&str]) -> Vec<Project> {
        prefixes
            .iter()
            .enumerate()
            .map(|(i, prefix)| {
                let folder = fake.dir.join(format!("p{i}"));
                std::fs::create_dir_all(folder.join(".beads")).unwrap();
                std::fs::write(folder.join("prefix"), prefix).unwrap();
                Project::Beads(Store {
                    folder: folder.display().to_string(),
                })
            })
            .collect()
    }

    #[tokio::test]
    async fn resolves_a_bare_id_only_to_the_one_store_with_its_prefix() {
        let fake = Fake::new("resolve", "exit 1", &bd());
        let projects = stores(&fake, &["tst", "ctx", "ctx"]);
        let work = fake.work(projects.clone());
        let r = work.resolve("tst-qq9.1").await.unwrap();
        assert_eq!(
            r.to_string(),
            format!("bead:n1:{}#tst-qq9.1", projects[0].name())
        );
        let shared = work.resolve("ctx-1").await.unwrap_err().to_string();
        assert!(shared.contains("could be in"), "{shared}");
        let none = work.resolve("zz-1").await.unwrap_err().to_string();
        assert!(none.contains("no Beads store"), "{none}");
        assert_eq!(fake.runs("bd").len(), 3, "each prefix asked once");
        let written = format!("bead:n1:{}#ctx-1", projects[1].name());
        assert_eq!(work.resolve(&written).await.unwrap().to_string(), written);
        assert_eq!(work.resolve("a/b#2").await.unwrap().to_string(), "gh:a/b#2");
        assert!(work.resolve("not a ref").await.is_err());
    }

    #[tokio::test]
    async fn a_node_started_again_asks_bd_for_no_prefix_it_was_told() {
        let fake = Fake::new("kept-prefixes", "exit 1", &bd());
        let projects = stores(&fake, &["tst", "ctx"]);
        let kept = fake.dir.join("kept");
        let start = || {
            Issues::keeping(
                super::super::config::Config {
                    projects: projects.clone(),
                    ..Default::default()
                },
                "n1",
                super::super::github::Gh::new(fake.dir.join("gh").display().to_string()),
                super::super::beads::Bd::new(fake.dir.join("bd").display().to_string()),
                Some(kept.clone()),
            )
        };
        start().resolve("tst-1").await.unwrap();
        assert_eq!(fake.runs("bd").len(), 2, "each store asked once");
        let again = start();
        assert!(again.resolve("ctx-1").await.is_ok());
        assert_eq!(
            fake.runs("bd").len(),
            2,
            "the node started again asked none"
        );
    }

    #[tokio::test]
    async fn a_store_whose_prefix_cannot_be_read_stops_resolution() {
        let fake = Fake::new("unreadable", "exit 1", &bd());
        let mut projects = stores(&fake, &["tst"]);
        let folder = fake.dir.join("no-store");
        projects.push(Project::Beads(Store {
            folder: folder.display().to_string(),
        }));
        // A folder that is not there holds no issue.
        let work = fake.work(projects);
        work.resolve("tst-1").await.unwrap();
        assert_eq!(work.beads_now().await.unwrap().len(), 1);
        std::fs::create_dir(&folder).unwrap();
        assert!(work.beads_now().await.is_err());
        let error = work.resolve("tst-1").await.unwrap_err();
        assert!(
            format!("{error:#}").contains("no Beads store in"),
            "{error:#}"
        );
    }

    #[tokio::test]
    async fn reads_one_item_from_either_tracker() {
        let fake = Fake::new("item", &fixture("item.json"), &bd());
        let mut projects = stores(&fake, &["tst", "tst"]);
        projects.push(Project::GitHub(Repo {
            name: "example-owner/ahjo".into(),
            checkout: None,
        }));
        let work = fake.work(projects.clone());
        let bead = work
            .item(
                &work
                    .resolve(&format!("bead:n1:{}#tst-qq9.2", projects[0].name()))
                    .await
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bead.title, "Show a failed store as failed");
        assert_eq!(bead.family.blockers.len(), 2);
        let family: Vec<(String, bool)> = work
            .family(&bead)
            .into_iter()
            .map(|i| (i.id, i.body.is_empty()))
            .collect();
        assert_eq!(
            family,
            vec![
                ("tst-qq9".to_string(), true),
                ("tst-qq9.1".to_string(), true)
            ],
            "the parent and the blocker read, without their text; ctx-5t7 is in no store read"
        );
        assert_eq!(
            work.reference_line(&bead).await,
            format!(
                "bead tst-qq9.2 ({}): Show a failed store as failed",
                projects[0].name()
            )
        );
        let issue = work
            .item(&work.resolve("example-owner/ahjo#51").await.unwrap())
            .await
            .unwrap();
        assert_eq!(fake.runs("gh"), vec!["owner=example-owner name=ahjo"]);
        assert_eq!(
            work.reference_line(&issue).await,
            "issue example-owner/ahjo#51: Example work item"
        );
        for missing in [
            format!("bead:n1:{}#tst-404", projects[0].name()),
            format!("bead:n2:{}#tst-1", projects[0].name()),
            "bead:n1:/elsewhere#tst-1".into(),
        ] {
            let r = ahjo_issue_contract::issue_ref::parse_resolved(&missing).unwrap();
            assert!(work.item(&r).await.is_err(), "{missing}");
        }
    }
}
