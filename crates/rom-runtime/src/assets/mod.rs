//! CSP-sandboxed assets, HMAC-SHA256 signed URLs, HTML subtree isolation, and attachment storage.

pub mod attachments;
pub mod headers;
pub mod signer;
pub mod subtree;

pub use attachments::{
    AttachmentStore, DEFAULT_MAX_ATTACHMENT_BYTES, StoredAttachment, safe_attachment_extension,
};
pub use headers::{
    ASSET_CACHE_CONTROL, ASSET_ROUTE_PREFIX, ATTACHMENT_UPLOAD_ROUTE_PREFIX,
    DOWNLOAD_CONTENT_SECURITY_POLICY, HTML_CONTENT_SECURITY_POLICY, SVG_CONTENT_SECURITY_POLICY,
    asset_response_headers, download_content_disposition, inline_asset_mime_type,
    is_safe_download_mime_type, is_xml_document_mime_type,
};
pub use signer::{AssetClaims, AssetSigner, FileIdentity, SignAssetOptions, SignedAsset};
pub use subtree::{
    PREVIEW_ASSET_EXTENSIONS, is_html_entry_path, is_preview_asset_extension,
    resolve_html_subresource,
};
