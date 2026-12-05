//! The `attachment` toolkit: prepare and discard thread attachments.
//!
//! A file only reaches a thread through a prepared upload, so the runtime owns the path and the
//! agent never names an arbitrary one.

use super::{FILES_WRITE, ToolSpec, Toolkit, integer, object, string};

/// Every `attachment` toolkit tool.
pub(crate) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec::new(
            "t3_attachment_prepare_upload",
            "Reserve an attachment slot for a thread and answer with the upload target the client posts the bytes to.",
            Toolkit::Attachment,
            FILES_WRITE,
            || {
                object(
                    &[
                        ("threadId", string()),
                        ("name", string()),
                        ("sizeBytes", integer()),
                        ("mimeType", string()),
                    ],
                    &["threadId", "name"],
                )
            },
        ),
        ToolSpec::new(
            "t3_attachment_discard",
            "Delete a prepared attachment that the thread never sent.",
            Toolkit::Attachment,
            FILES_WRITE,
            || object(&[("attachmentId", string())], &["attachmentId"]),
        ),
    ]
}
