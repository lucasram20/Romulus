//! Provider-neutral pull request and issue models shared by every adapter.

use crate::error::ForgeError;

/// The `owner/name` a repository is addressed by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoSlug {
    pub owner: String,
    pub name: String,
}

impl RepoSlug {
    /// Parses `owner/name`, `group/sub/name`, or a clone URL into its parts.
    pub fn parse(value: &str) -> Result<Self, ForgeError> {
        let trimmed = value.trim().trim_end_matches('/');
        let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
        let path = match trimmed.split_once("://") {
            Some((_, rest)) => rest,
            None => trimmed,
        };
        let path = path.rsplit_once('@').map_or(path, |(_, rest)| rest);
        let segments: Vec<&str> = path
            .split(['/', '\\'])
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.len() < 2 {
            return Err(ForgeError::InvalidRepository {
                value: value.to_owned(),
                reason: "it must name an owner and a repository",
            });
        }
        let name = segments[segments.len() - 1];
        // Drop a host segment when a URL was given; a plain slug never has one.
        let mut owner_segments = segments[..segments.len() - 1].to_vec();
        if trimmed.contains("://") && owner_segments.len() > 1 {
            owner_segments.remove(0);
        }
        if trimmed.starts_with("git@") && owner_segments.len() > 1 {
            owner_segments.remove(0);
        }
        if owner_segments.is_empty() {
            return Err(ForgeError::InvalidRepository {
                value: value.to_owned(),
                reason: "it names no owner",
            });
        }
        Ok(Self {
            owner: owner_segments.join("/"),
            name: name.to_owned(),
        })
    }

    /// `owner/name`.
    pub fn name_with_owner(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

impl std::fmt::Display for RepoSlug {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.name_with_owner())
    }
}

/// Whether a pull request is still open, was closed, or was merged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PullRequestState {
    #[default]
    Open,
    Closed,
    Merged,
}

impl PullRequestState {
    /// The lowercase name the wire contracts use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Merged => "merged",
        }
    }
}

/// Which pull requests a listing asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PullRequestListState {
    #[default]
    Open,
    Closed,
    All,
}

impl PullRequestListState {
    /// The lowercase name the wire contracts use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }
}

/// Who wrote a comment or opened a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Actor {
    pub login: String,
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
}

/// A label a host applies to a pull request or issue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    pub color: Option<String>,
}

/// One pull request, in the shape every provider is reduced to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestSummary {
    pub provider: &'static str,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: PullRequestState,
    pub is_draft: bool,
    pub head_branch: String,
    pub base_branch: String,
    pub head_sha: Option<String>,
    pub author: Option<Actor>,
    pub labels: Vec<Label>,
    pub additions: u32,
    pub deletions: u32,
    pub changed_files: u32,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub merged_at: Option<String>,
    pub closed_at: Option<String>,
}

/// Which kind of conversation entry a comment is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CommentKind {
    #[default]
    IssueComment,
    ReviewComment,
    Review,
}

/// One comment on a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestComment {
    pub id: String,
    pub kind: CommentKind,
    pub author: Option<Actor>,
    pub body: String,
    pub created_at: Option<String>,
    pub url: Option<String>,
}

/// How a review judges the pull request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReviewVerdict {
    #[default]
    Comment,
    Approve,
    RequestChanges,
}

/// A review to submit.
#[derive(Debug, Clone, Default)]
pub struct SubmitReview {
    pub body: String,
    pub verdict: ReviewVerdict,
    pub commit_id: Option<String>,
}

/// Which pull requests to list.
#[derive(Debug, Clone, Default)]
pub struct ListPullRequestsQuery {
    pub state: PullRequestListState,
    pub limit: u32,
    pub author: Option<String>,
    pub base: Option<String>,
    pub head: Option<String>,
}

/// A pull request to open.
#[derive(Debug, Clone, Default)]
pub struct CreatePullRequest {
    pub title: String,
    pub body: String,
    pub head_branch: String,
    pub base_branch: String,
    pub draft: bool,
}

/// Whether an issue is open or closed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IssueStateCategory {
    #[default]
    Open,
    Closed,
}

impl IssueStateCategory {
    /// The lowercase name the wire contracts use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
        }
    }
}

/// An issue's tracker-specific state plus which side of open/closed it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueState {
    pub name: String,
    pub category: IssueStateCategory,
}

/// One issue, without its comments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueSummary {
    pub tracker: &'static str,
    pub key: String,
    /// How the tracker writes the key for people: `#12` or `ENG-12`.
    pub display_key: String,
    pub title: String,
    pub url: String,
    pub state: IssueState,
    pub author: Option<Actor>,
    pub labels: Vec<Label>,
    pub assignees: Vec<Actor>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub closed_at: Option<String>,
    pub comment_count: u32,
}

/// One comment on an issue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueComment {
    pub id: String,
    pub author: Option<Actor>,
    pub body: String,
    pub created_at: Option<String>,
    pub url: Option<String>,
    /// Hidden from the customer, as a Jira Service Management internal note is.
    pub internal: bool,
}

/// An issue with its body and comments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueDetail {
    pub summary: IssueSummary,
    pub body: String,
    pub comments: Vec<IssueComment>,
}

/// Which issues to list.
#[derive(Debug, Clone, Default)]
pub struct ListIssuesQuery {
    pub state: IssueListState,
    pub limit: u32,
    pub search: Option<String>,
    pub labels: Vec<String>,
    pub assignee: Option<String>,
}

/// Whether a listing asks for open, closed, or both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IssueListState {
    #[default]
    Open,
    Closed,
    All,
}

impl IssueListState {
    /// The lowercase name the wire contracts use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }
}

/// An issue to file.
#[derive(Debug, Clone, Default)]
pub struct CreateIssue {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
}

/// The fields an update rewrites; `None` leaves a field alone.
#[derive(Debug, Clone, Default)]
pub struct UpdateIssue {
    pub title: Option<String>,
    pub body: Option<String>,
    pub labels: Option<Vec<String>>,
    pub assignees: Option<Vec<String>>,
    pub state: Option<String>,
}

impl UpdateIssue {
    /// Whether this update asks for nothing.
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.body.is_none()
            && self.labels.is_none()
            && self.assignees.is_none()
            && self.state.is_none()
    }
}

/// What filing an issue produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueCreation {
    pub key: String,
    pub display_key: String,
    pub url: String,
}

/// Normalizes a host timestamp to RFC 3339 UTC, keeping unparsable text as-is.
pub fn normalize_timestamp(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(value) {
        return Some(
            parsed
                .with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        );
    }
    for format in [
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%dT%H:%M:%S%z",
        "%Y-%m-%d %H:%M:%S%.f%z",
    ] {
        if let Ok(parsed) = chrono::DateTime::parse_from_str(value, format) {
            return Some(
                parsed
                    .with_timezone(&chrono::Utc)
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            );
        }
    }
    Some(value.to_owned())
}

/// Percent-encodes one path segment, as GitLab and Bitbucket project ids require.
pub fn encode_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(char::from(byte));
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

struct PendingHeredoc {
    tag: String,
    strip_tabs: bool,
}

fn next_char_end(script: &str, idx: usize) -> usize {
    match script.get(idx..).and_then(|s| s.chars().next()) {
        Some(ch) => idx + ch.len_utf8(),
        None => script.len(),
    }
}

fn parse_heredoc_opener(script: &str, index: usize) -> Option<(PendingHeredoc, usize)> {
    let rest = script.get(index..)?;
    if !rest.starts_with("<<") || rest.starts_with("<<<") {
        return None;
    }
    let mut cursor = index + 2;
    if script.get(cursor..).is_some_and(|s| s.starts_with('-')) {
        cursor += 1;
    }
    let strip_tabs = cursor > index + 2;
    while let Some(ch) = script.get(cursor..).and_then(|s| s.chars().next()) {
        if ch == ' ' || ch == '\t' {
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    let mut tag = String::new();
    let mut quote: Option<char> = None;
    while let Some(ch) = script.get(cursor..).and_then(|s| s.chars().next()) {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
                cursor += ch.len_utf8();
            } else {
                tag.push(ch);
                cursor += ch.len_utf8();
            }
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                cursor += ch.len_utf8();
            }
            '\\' => {
                cursor += 1;
                if let Some(escaped) = script.get(cursor..).and_then(|s| s.chars().next()) {
                    tag.push(escaped);
                    cursor += escaped.len_utf8();
                }
            }
            ' ' | '\t' | '\r' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => break,
            other => {
                tag.push(other);
                cursor += other.len_utf8();
            }
        }
    }
    if tag.is_empty() || quote.is_some() {
        return None;
    }
    Some((PendingHeredoc { tag, strip_tabs }, cursor))
}

fn skip_heredoc_body(script: &str, mut index: usize, heredoc: &PendingHeredoc) -> usize {
    if script.as_bytes().get(index) == Some(&b'\n') {
        index += 1;
    }
    while index < script.len() {
        let line_end = script[index..]
            .find('\n')
            .map_or(script.len(), |rel| index + rel);
        let raw_line = script[index..line_end]
            .strip_suffix('\r')
            .unwrap_or(&script[index..line_end]);
        let candidate = if heredoc.strip_tabs {
            raw_line.trim_start_matches('\t')
        } else {
            raw_line
        };
        index = if line_end < script.len() {
            line_end + 1
        } else {
            script.len()
        };
        if candidate == heredoc.tag {
            return index;
        }
    }
    script.len()
}

/// Strips shell quoted strings, comments, and heredoc bodies while treating `<<<` here-strings
/// as ordinary redirection tokens so commands following a here-string are never swallowed.
#[must_use]
pub fn shell_code_without_carried_text(script: &str) -> String {
    let bytes = script.as_bytes();
    let mut out = String::with_capacity(script.len());
    let mut pending: Vec<PendingHeredoc> = Vec::new();
    let mut word_start = true;
    let mut index = 0usize;

    while index < bytes.len() {
        let b = bytes[index];
        if b == b'\n' && !pending.is_empty() {
            out.push('\n');
            for heredoc in pending.drain(..) {
                if index >= bytes.len() {
                    break;
                }
                index = skip_heredoc_body(script, index, &heredoc);
            }
            word_start = true;
            continue;
        }
        if b == b'\\' {
            let next_idx = next_char_end(script, index + 1);
            if let Some(chunk) = script.get(index..next_idx) {
                out.push_str(chunk);
            }
            index = next_idx;
            word_start = false;
            continue;
        }
        if script[index..].starts_with("$'") {
            let mut end = index + 2;
            while end < bytes.len() && bytes[end] != b'\'' {
                end = if bytes[end] == b'\\' {
                    next_char_end(script, end + 1)
                } else {
                    next_char_end(script, end)
                };
            }
            index = (end + 1).min(bytes.len());
            out.push_str("''");
            word_start = false;
            continue;
        }
        if b == b'\'' {
            let close = script[index + 1..]
                .find('\'')
                .map_or(bytes.len(), |rel| index + 1 + rel + 1);
            index = close;
            out.push_str("''");
            word_start = false;
            continue;
        }
        if b == b'"' {
            let mut end = index + 1;
            while end < bytes.len() && bytes[end] != b'"' {
                end = if bytes[end] == b'\\' {
                    next_char_end(script, end + 1)
                } else {
                    next_char_end(script, end)
                };
            }
            index = (end + 1).min(bytes.len());
            out.push_str("''");
            word_start = false;
            continue;
        }
        if b == b'#' && word_start {
            let line_end = script[index..]
                .find('\n')
                .map_or(bytes.len(), |rel| index + rel);
            index = line_end;
            word_start = false;
            continue;
        }
        if script[index..].starts_with("<<<") {
            // A here-string, not a heredoc whose delimiter starts after `<<`.
            out.push_str("<<<");
            index += 3;
            word_start = false;
            continue;
        }
        if b == b'<'
            && let Some((heredoc, next_idx)) = parse_heredoc_opener(script, index)
        {
            out.push_str(&script[index..next_idx]);
            pending.push(heredoc);
            index = next_idx;
            word_start = false;
            continue;
        }
        let ch = script[index..].chars().next().unwrap_or('\0');
        out.push(ch);
        word_start = ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(');
        index += ch.len_utf8();
    }
    out
}

fn contains_pr_create_command(code: &str) -> bool {
    let tokens: Vec<&str> = code
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')'))
        .filter(|tok| !tok.is_empty())
        .collect();
    tokens.windows(3).any(|w| {
        matches!(
            w,
            ["gh", "pr", "create"]
                | ["glab", "mr", "create"]
                | ["tea", "pr", "create"]
                | ["bb", "pr", "create"]
        )
    }) || tokens
        .windows(4)
        .any(|w| w == ["az", "repos", "pr", "create"])
}

fn is_change_request_url(candidate: &str) -> bool {
    let Ok(parsed) = url::Url::parse(candidate) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let segments: Vec<&str> = parsed
        .path_segments()
        .map(|segs| segs.filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    if segments.len() >= 4
        && matches!(segments[2], "pull" | "pulls" | "pull-requests")
        && segments[3].parse::<u64>().is_ok_and(|n| n > 0)
    {
        return true;
    }
    if let Some(dash) = segments.iter().position(|&s| s == "-")
        && dash >= 2
        && segments.get(dash + 1) == Some(&"merge_requests")
        && segments
            .get(dash + 2)
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|n| n > 0)
    {
        return true;
    }
    if let Some(pr_idx) = segments.iter().position(|&s| s == "pullrequest")
        && pr_idx >= 2
        && segments
            .get(pr_idx + 1)
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|n| n > 0)
    {
        return true;
    }
    false
}

/// Extracts pull/merge request URLs created by a shell command (`gh pr create`, `glab mr create`,
/// etc.) from its stdout/stderr output, handling commands preceded by shell here-strings (`<<<`)
/// and heredocs (`<<'EOF' ... EOF`).
#[must_use]
pub fn extract_created_pr_urls(command: &str, output: &str) -> Vec<String> {
    let code = shell_code_without_carried_text(command);
    if !contains_pr_create_command(&code) {
        return Vec::new();
    }
    let mut urls = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
            && !trimmed.chars().any(char::is_whitespace)
            && is_change_request_url(trimmed)
            && !urls.iter().any(|existing| existing == trimmed)
        {
            urls.push(trimmed.to_owned());
        }
    }
    urls
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_pr_url_created_after_shell_here_string_and_heredoc() {
        let command = r#"grep -q fix <<< "fix branch" && gh pr create --title "Fix" --body-file - <<'EOF'
Summary body with <<< and details
EOF"#;
        let output = "Creating pull request...\nhttps://github.com/lucasram20/Romulus/pull/123\n";
        let urls = extract_created_pr_urls(command, output);
        assert_eq!(
            urls,
            vec!["https://github.com/lucasram20/Romulus/pull/123".to_owned()]
        );

        let after_herestring_only = "cat <<< 'hello'\nglab mr create --title 'MR'";
        let mr_output = "https://gitlab.com/org/sub/app/-/merge_requests/77\n";
        assert_eq!(
            extract_created_pr_urls(after_herestring_only, mr_output),
            vec!["https://gitlab.com/org/sub/app/-/merge_requests/77".to_owned()]
        );

        // Quoted `gh pr create` inside echo does not count as creating a PR.
        assert!(
            extract_created_pr_urls(
                "echo 'gh pr create'",
                "https://github.com/lucasram20/Romulus/pull/123\n"
            )
            .is_empty()
        );
    }
}
