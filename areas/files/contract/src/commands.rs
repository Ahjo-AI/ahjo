//! File command arguments and their answers.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Diff, Listing, Matches, Progress, Recent, RepoStatus, Root};

/// The most entries `file_list` gives at once unless asked for more.
pub const LIST_LIMIT: usize = 1000;

/// List the roots or the entries in one folder, by name, a page at a time.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileList {
    /// Folder to list. Omit it to list the node's roots.
    #[schemars(extend("x-ahjo-cli-positional" = true))]
    pub path: Option<String>,
    /// Most entries to give. Defaults to 1000; next_cursor says where the rest go on.
    #[schemars(range(min = 1))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Go on after this entry: the next_cursor of the page before. Best effort: an entry added or removed between pages shows by where its name falls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// Read a text file, whole or some of its lines, with its version. Use --base64 for bytes.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileRead {
    /// File to read.
    pub path: String,
    /// Return the bytes as base64, in full. The default is text, up to 256 KiB.
    #[serde(default)]
    pub base64: bool,
    /// First line to give, from 1. The answer says which lines it gave and how many the file has.
    #[schemars(range(min = 1))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// How many lines to give, from line (or the first), up to 256 KiB. Defaults to the rest, for a chat up to 32 KiB.
    #[schemars(range(min = 1))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<usize>,
}

/// Show a file's diff against HEAD.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileDiff {
    /// File to compare.
    pub path: String,
    /// Include every line of the file around the changes.
    pub whole: Option<bool>,
}

/// List files in the repository that differ from HEAD.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileListChanges {
    /// Folder or file in the repository.
    pub path: String,
}

/// List what changed most recently under the roots or in one folder.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileListRecent {
    /// Folder to scope the list to. Its files are listed individually.
    pub path: Option<String>,
}

/// Create a file, or replace one from the version you read (base). Text the file already has is a no-op.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileWrite {
    /// File to write.
    pub path: String,
    /// File contents. With --base64, give the encoded bytes here.
    pub text: String,
    /// Version file_read gave. Needed to replace an existing file; refused as file_changed when the file changed since.
    pub base: Option<String>,
    /// Only create: refused as already_exists when the name is taken.
    pub new: Option<bool>,
    /// Decode the contents from base64.
    #[serde(default)]
    pub base64: bool,
    /// Replace an existing file without a base, whatever it now holds.
    #[serde(default)]
    pub replace: bool,
}

/// Create a folder.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileCreateFolder {
    /// Folder to create.
    pub path: String,
}

/// Move or rename a file or folder to a free name; never replaces.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileMove {
    /// File or folder to move.
    pub path: String,
    /// New path, including the new name.
    pub to: String,
    /// Version file_read gave, for a file: refused as file_changed when it changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// Delete a file, or a folder with everything in it.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileDelete {
    /// File or folder to delete.
    pub path: String,
    /// Version file_read gave, for a file: refused as file_changed when it changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// Find files by name, path or words, across the roots or under one folder.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileSearchPaths {
    /// Path or words to find. With --under, match this text in names and paths.
    pub query: String,
    /// Search only under this folder. Can include hidden folders when named explicitly.
    pub under: Option<String>,
    /// Search across the roots, giving results from this folder priority.
    pub near: Option<String>,
    /// Search next to --near, without walking the roots.
    pub beside: Option<bool>,
}

/// Find text under a folder: matching lines in path order, 200 at a time.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileSearch {
    /// Folder to search.
    pub path: String,
    /// Text to look for within files.
    pub query: String,
    /// Go on after the last match given: the next_cursor of the answer before. Best effort: a file changed between pages is read as it is then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// Copy to another folder on this node.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileCopy {
    /// File or folder to copy.
    pub path: String,
    /// Folder to copy into.
    pub to: String,
    /// Node to copy to. Omit it to copy on this node.
    pub to_node: Option<String>,
}

/// Resume a failed local copy.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileResume {
    /// Id of the transfer to resume.
    pub id: String,
}

/// Read local copy progress.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileShowTransfer {
    /// Id of the transfer to read.
    pub id: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct FileListed {
    pub node: String,
    #[serde(flatten)]
    pub content: ListContent,
    /// More entries follow: pass this as cursor for the next page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ListContent {
    Roots { roots: Vec<Root> },
    Folder(Listing),
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct FileReadResult {
    pub node: String,
    pub path: String,
    pub size: usize,
    pub version: String,
    #[serde(flatten)]
    pub content: ReadContent,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ReadContent {
    Text {
        text: String,
        /// The text stops short of what was asked, at 256 KiB, or 32 KiB for a chat that gave no lines.
        truncated: bool,
        /// The first line given, from 1.
        line: usize,
        /// How many lines were given; a line cut short counts.
        lines: usize,
        /// How many lines the file has.
        total_lines: usize,
        /// What is missing and what gives it, when the text stops short for a chat.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shortened: Option<String>,
    },
    Base64 {
        data: String,
    },
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct FileWritten {
    pub node: String,
    pub path: String,
    /// The file's version now: the base for the next write.
    pub version: String,
    /// The file already held this; nothing was written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchanged: bool,
    /// Decoded byte count of a base64 write.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<usize>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct FilePath {
    pub node: String,
    pub path: String,
    /// A moved file's version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct FileDeleted {
    pub node: String,
    pub path: String,
    pub deleted: bool,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct FileSearched {
    pub node: String,
    #[serde(flatten)]
    pub results: Matches,
    /// More matches may follow: pass this as cursor to go on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct FileTransferResult {
    pub node: String,
    pub id: String,
    pub to_node: String,
    pub transfer: Progress,
}

/// Read the modification time of each path under the roots.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileStat {
    /// Paths to check, in the order to report their times.
    pub paths: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct FileStated {
    /// Unix milliseconds for each path, or null when it is missing or outside the roots.
    pub times: Vec<Option<u64>>,
}

/// The most bytes `file_read_image` gives: what multimodal clients take in one
/// image.
pub const MAX_IMAGE_BYTES: u64 = 5 << 20;

/// The longest side, in pixels, `file_read_image` gives.
pub const MAX_IMAGE_SIDE: u32 = 8000;

/// List the PNG, JPEG and WebP images under a folder, newest first.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileListImages {
    /// Folder to look in, such as a project's or session's screenshot folder. Its hidden and build folders are skipped unless named.
    pub folder: String,
    /// How many images to answer, newest first. Defaults to 50, at most 200.
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<usize>,
}

/// Show a PNG, JPEG or WebP image from a folder as an image, with its size.
/// The picture is also in the result's `image` as base64 `data` with its
/// `mime_type`: a client that shows no image content can see it by opening
/// that as a data URI.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileReadImage {
    /// Folder the image is in, as file_list_images was given it.
    pub folder: String,
    /// The image's path from the folder, as file_list_images answers it.
    pub path: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct FileImages {
    pub node: String,
    /// The folder, links resolved.
    pub folder: String,
    pub images: Vec<ImageEntry>,
    /// More images were there, or the walk stopped before seeing them all.
    pub truncated: bool,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ImageEntry {
    /// From the folder, parts joined by `/`.
    pub path: String,
    /// By its name; file_read_image checks the bytes themselves.
    pub mime_type: String,
    pub size: u64,
    /// Milliseconds since the Unix epoch.
    pub modified: u64,
    /// Over the most file_read_image gives.
    pub too_large: bool,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct FileImage {
    pub node: String,
    pub folder: String,
    pub path: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub size: u64,
    /// Milliseconds since the Unix epoch.
    pub modified: u64,
    pub version: String,
    /// The image itself. MCP gives it as image content; the command line's
    /// --json as base64.
    #[schemars(extend("x-ahjo-image" = true))]
    pub image: ImageData,
}

/// An image's bytes as base64, and what they are.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ImageData {
    pub mime_type: String,
    pub data: String,
}

ahjo_core::typed_commands! {
    names NAMES;
    FileList => "file_list", FileListed;
    FileRead => "file_read", FileReadResult;
    FileDiff => "file_diff", Diff;
    FileListChanges => "file_list_changes", RepoStatus;
    FileListRecent => "file_list_recent", Recent;
    FileWrite => "file_write", FileWritten;
    FileCreateFolder => "file_create_folder", FilePath;
    FileMove => "file_move", FilePath;
    FileDelete => "file_delete", FileDeleted;
    FileSearchPaths => "file_search_paths", Matches;
    FileSearch => "file_search", FileSearched;
    FileShowTransfer => "file_show_transfer", FileTransferResult;
    FileStat => "file_stat", FileStated;
    FileListImages => "file_list_images", FileImages;
    FileReadImage => "file_read_image", FileImage;
    FileCopy => "file_copy", FileTransferResult, timeout std::time::Duration::from_secs(70);
    FileResume => "file_resume", FileTransferResult, timeout std::time::Duration::from_secs(70);
}
