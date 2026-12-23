# Releases: the settings, the key and how to undo them

A public release of Ahjo Swarm, Ahjo Desk and Ahjo Brain is a GitHub release of `Ahjo-AI/ahjo` made by
[`.github/workflows/release.yml`](../.github/workflows/release.yml) when an
admin pushes a tag `vX.Y.Z` equal to the workspace version (`Cargo.toml`).
`install.sh` checks its download against the release's `SHA256SUMS`, and
`ahjo upgrade --release` also checks `SHA256SUMS.minisig` against the
Minisign key compiled into the build that runs it
(`bin/ahjo/src/install/release-key.pub`). [`SECURITY.md`](../SECURITY.md)
says what that protects. This page is for whoever holds admin on the
repository. The commands use `gh` signed in as that admin, with
`R=Ahjo-AI/ahjo`.

Deploy's own tags (`v13`, `v14`, ... from `skills/change-ahjo/deploy`) are
single numbers. No setting here matches them: they start no workflow, need
no bypass and never reach the release environment.

## The settings

| Setting | Value | Read it back |
|---|---|---|
| Environment `release` | the only place the secret `MINISIGN_SECRET_KEY` lives; deployments only from tags `v[0-9]*.[0-9]*.[0-9]*`; admins cannot bypass | `gh api repos/$R/environments/release`, `.../deployment-branch-policies`, `.../secrets` |
| Ruleset `release tags` | on tags `refs/tags/v[0-9]*.[0-9]*.[0-9]*`: creating, moving and deleting them is refused to all but the repository admin role | `gh api repos/$R/rulesets` |
| Immutable releases | on: a published release's assets and tag cannot change | `gh api repos/$R/immutable-releases` |
| Private vulnerability reporting | on | `gh api repos/$R/private-vulnerability-reporting` |
| Discussions | on | `gh api repos/$R --jq .has_discussions` |
| Variable `AHJO_RELEASE_DRAFT` | unset; `true` makes a run leave its release a draft | `gh variable list -R $R` |

Rulesets and environment tag rules use `fnmatch` patterns, which cannot say
"digits only": `v[0-9]*.[0-9]*.[0-9]*` also matches `v1.2.3-rc1`. The
workflow's own trigger, `v[0-9]+.[0-9]+.[0-9]+`, is exact, and its first job
refuses a tag that is not `v` plus the workspace version or is not on main.

## Make a release

First see what a stranger gets: `heavy run --memory 8 --
scripts/fresh-machine-check --dir <new folder>` builds this checkout as a
release, installs it with `install.sh` on a throwaway Ubuntu 24.04 VM as a
user who has only tmux, git and bd, and checks the node, its areas, that
nothing names this machine, the app and `ahjo uninstall` (about 8 minutes
under QEMU without KVM; its `--help` says more). It logs how long
`install.sh` takes until the node answers and the app then takes to connect. `scripts/follow-machine-check`, run the
same way, does the same for a second Linux machine that follows a node
(`docs/other-machines.md`, Linux): two VMs, the one line, and an update the
follower takes by itself. Tailscale is a stand-in there; its `--help` says
what that leaves unproven.
`scripts/fresh-desk-check`, run with `--memory 9`, does it for Ahjo Desk
alone, on a VM without tmux, git and bd: `install.sh desk`, an ask whose
answer reaches the agent waiting for it, the app finding its server, an
uninstall that keeps the asks, and the desk set up again from a backup (about
12 minutes).
`scripts/fresh-brain-check`, run the same way, does it for Ahjo Brain alone,
on a VM with git but without tmux and bd: `install.sh brain`, pages written
and found by their words and by their meaning, the app finding its server,
and an uninstall that keeps the pages.

The release carries what Brain searches by meaning with, which
`scripts/brain-model` fetches, pinned by hash. Keep onnxruntime at the version
that script names: later builds can report to Microsoft.

Bump `[workspace.package] version` in `Cargo.toml` on main, then tag that
commit with the release notes as the tag's message and push the tag:

```sh
git tag -a v0.1.0 -F notes && git push origin refs/tags/v0.1.0
```

Then all of CI runs on the tagged commit, the binaries are built on
`ubuntu-22.04`, signed and attested, and a draft with every asset is made
and published. With `AHJO_RELEASE_DRAFT` set to `true` it stops at the
draft; publish it with `gh release edit v0.1.0 -R $R --draft=false
--latest`, or delete the draft and the tag to drop it.

A failed run publishes nothing, but may leave a draft. Delete the draft
(`gh release delete v0.1.0 -R $R --yes`, which keeps the tag), then re-run
the failed jobs; to release another commit instead, delete the tag too
(`git push origin :refs/tags/v0.1.0`) and tag again. A published release is
immutable: fix forward with a new version.

## Rotate the key

The signing step refuses a signature that neither this release's key nor the
latest published release's key verifies, so a rotation is two releases.

1. Make the new pair where nothing keeps it:
   `K=$(mktemp -d) && minisign -G -W -p $K/minisign.pub -s $K/minisign.key`.
2. Copy `$K/minisign.pub` over `bin/ahjo/src/install/release-key.pub`
   (keep both lines; the second is the 56-character key), and release that
   commit as usual. The old key signs it; each machine that upgrades to it
   trusts the new key from then on.
3. Once it is published, replace the secret and destroy the local copy,
   which must not outlive this step:
   `gh secret set MINISIGN_SECRET_KEY --env release -R $R < $K/minisign.key && shred -u $K/* && rmdir $K`.
   The next release is signed with the new key.
4. A machine that has not upgraded to the release of step 2 by then refuses
   every later one. It upgrades in two steps, `ahjo upgrade --release <that
   version>` and then `ahjo upgrade --release latest`; say so in the notes
   of each later release while such machines may remain, or have them
   install again.

A key that leaked, may have, or was lost cannot sign its own successor
(`SECURITY.md`, "A leaked release key is retired"):

1. Take it out at once: `gh secret delete MINISIGN_SECRET_KEY --env release -R $R`.
2. Make a new pair as above, put the new public key in `release-key.pub` and
   the new secret in the environment, and release. The signing step accepts
   it because the release carries the key that signed it.
3. Say in the README and in that release's notes that everyone installs
   again with the install command: until a machine does, its `ahjo upgrade
   --release` refuses every release signed with the new key.

## Undo each setting

Each line puts the repository back as it was before the release settings
(tested on a scratch repository, 2026-12-19):

| Setting | Undo |
|---|---|
| Environment `release` and its secret | `gh api -X DELETE repos/$R/environments/release` (the secret goes with it) |
| Ruleset `release tags` | find its id, then delete it (below) |
| Immutable releases | `gh api -X DELETE repos/$R/immutable-releases` (releases published while it was on stay immutable) |
| Private vulnerability reporting | `gh api -X DELETE repos/$R/private-vulnerability-reporting` |
| Discussions | `gh api -X PATCH repos/$R -F has_discussions=false` |
| `AHJO_RELEASE_DRAFT` | `gh variable delete AHJO_RELEASE_DRAFT -R $R` |

The ruleset by its name:

```sh
id=$(gh api repos/$R/rulesets --jq '.[] | select(.name == "release tags") | .id')
[ -n "$id" ] && gh api -X DELETE "repos/$R/rulesets/$id"
```

To apply them again:

```sh
gh api -X PUT repos/$R/environments/release -F can_admins_bypass=false \
  -F 'deployment_branch_policy[protected_branches]=false' \
  -F 'deployment_branch_policy[custom_branch_policies]=true'
gh api -X POST repos/$R/environments/release/deployment-branch-policies \
  -f name='v[0-9]*.[0-9]*.[0-9]*' -f type=tag
gh secret set MINISIGN_SECRET_KEY --env release -R $R < minisign.key
gh api -X POST repos/$R/rulesets --input - <<'EOF'
{"name":"release tags","target":"tag","enforcement":"active",
 "conditions":{"ref_name":{"include":["refs/tags/v[0-9]*.[0-9]*.[0-9]*"],"exclude":[]}},
 "rules":[{"type":"creation"},{"type":"update"},{"type":"deletion"}],
 "bypass_actors":[{"actor_id":5,"actor_type":"RepositoryRole","bypass_mode":"always"}]}
EOF
gh api -X PUT repos/$R/immutable-releases
gh api -X PUT repos/$R/private-vulnerability-reporting
gh api -X PATCH repos/$R -F has_discussions=true
```

Deleting the environment deletes the only copy of the secret key. A new
pair then signs the next release, and every installed `ahjo` refuses it
until it is installed again, as after a leak (above). To stop releases
without losing the key, delete only the environment's tag rule: with no rule
left, no tag can reach the environment.

```sh
gh api -X DELETE repos/$R/environments/release/deployment-branch-policies/$(gh api repos/$R/environments/release/deployment-branch-policies --jq '.branch_policies[0].id')
```
