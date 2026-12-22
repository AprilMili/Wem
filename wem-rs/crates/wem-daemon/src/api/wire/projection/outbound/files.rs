//! fs.* 的投影：目录清单、文件读取内容与写回结果。
//!
//! 写回的冲突是业务分支（成功与冲突都投影成线上形状），不走错误码。

use wem_protocol::wire::agent::files::{
    DirectoryEntryView, DirectoryListingView, FileContentView, FileWriteConflictView,
    FileWriteOutcome,
};

/// fs.list 的一项：名字、路径、种类、大小、修改时间一一对应
fn directory_entry_view(entry: &wem_agent::agent::sessions::DirectoryEntry) -> DirectoryEntryView {
    let wem_agent::agent::sessions::DirectoryEntry {
        name,
        path,
        is_directory,
        size_bytes,
        modified_at,
    } = entry;
    DirectoryEntryView {
        name: name.clone(),
        path: path.clone(),
        is_directory: *is_directory,
        size_bytes: *size_bytes,
        modified_at: modified_at.clone(),
    }
}

/// fs.list 的返回：条目逐条投影，「后面还有」原样带过去
pub(crate) fn directory_listing_view(
    listing: &wem_agent::agent::sessions::DirectoryListing,
) -> DirectoryListingView {
    DirectoryListingView {
        entries: listing.entries.iter().map(directory_entry_view).collect(),
        has_more: listing.has_more,
    }
}

/// fs.read 的返回：字段一一对应；认不出的字节按二进制处理，不转码，正文为空串
pub(crate) fn file_content_view(
    file: &wem_agent::agent::sessions::FileReadResult,
) -> FileContentView {
    let wem_agent::agent::sessions::FileReadResult {
        path,
        version,
        size_bytes,
        is_binary,
        content,
        truncated,
        returned_bytes,
    } = file;
    FileContentView {
        path: path.clone(),
        version: version.clone(),
        size_bytes: *size_bytes,
        is_binary: *is_binary,
        content: content.clone(),
        truncated: *truncated,
        returned_bytes: *returned_bytes,
    }
}

/// fs.write 的返回：成功与冲突都投影成线上形状（业务分支不走错误码）
pub(crate) fn file_write_outcome_view(
    outcome: &wem_agent::agent::sessions::FileWriteOutcome,
) -> FileWriteOutcome {
    let wem_agent::agent::sessions::FileWriteOutcome { version, conflict } = outcome;
    FileWriteOutcome {
        version: version.clone(),
        conflict: conflict.as_ref().map(|conflict| {
            let wem_agent::agent::sessions::FileWriteConflict {
                current_version,
                content,
            } = conflict;
            FileWriteConflictView {
                current_version: current_version.clone(),
                content: content.clone(),
            }
        }),
    }
}
