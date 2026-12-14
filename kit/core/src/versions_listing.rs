/// What `git for-each-ref` prints with [`LISTING`] for the tags `v*`. Its
/// own file, so the build scripts that embed the listing `include!` it.
pub const LISTING: &str =
    "%(refname:short)%1f%(*objectname)%1f%(creatordate:short)%1f%(contents)%1e";
