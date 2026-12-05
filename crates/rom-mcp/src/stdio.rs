//! The ACP stdio bridge: MCP over newline-delimited JSON on a child process's pipes.
//!
//! The transport is generic over [`AsyncBufRead`] and [`AsyncWrite`], so it is exercised entirely
//! in memory with `tokio::io::duplex` instead of spawning anything. Framing is byte-bounded: a
//! peer that never sends a newline gets a typed error instead of unbounded memory growth, and a
//! clean EOF ends the loop with `Ok`.

use std::sync::Arc;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::{
    error::{McpError, McpResult},
    protocol::McpCallerContext,
    server::McpServer,
};

/// The largest single frame the bridge buffers before refusing it, in bytes.
pub const MAX_STDIO_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// MCP over a child process's stdin and stdout, as an ACP agent expects it.
pub struct AcpMcpStdioBridge {
    server: Arc<McpServer>,
    caller: McpCallerContext,
}

impl AcpMcpStdioBridge {
    /// A bridge that trusts its parent process and grants every scope.
    pub fn new(server: Arc<McpServer>) -> Self {
        Self::with_caller(server, McpCallerContext::grant_all())
    }

    /// A bridge that answers as `caller`, so a test or a supervised agent can be narrower.
    pub fn with_caller(server: Arc<McpServer>, caller: McpCallerContext) -> Self {
        Self { server, caller }
    }

    /// The context every frame is answered with.
    pub fn caller(&self) -> &McpCallerContext {
        &self.caller
    }

    /// Reads frames from `reader` until EOF, writing one JSON line per answered request.
    ///
    /// Answers the number of frames answered; notifications are read and dropped.
    pub async fn run<R, W>(&self, mut reader: R, mut writer: W) -> McpResult<usize>
    where
        R: AsyncBufRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let mut line: Vec<u8> = Vec::new();
        let mut answered = 0_usize;

        loop {
            let mut consumed = 0_usize;
            let mut complete = false;
            let mut at_eof = false;
            {
                let available = reader
                    .fill_buf()
                    .await
                    .map_err(|error| McpError::transport(error.to_string()))?;
                if available.is_empty() {
                    at_eof = true;
                } else if let Some(index) = available.iter().position(|byte| *byte == b'\n') {
                    line.extend_from_slice(&available[..index]);
                    consumed = index + 1;
                    complete = true;
                } else {
                    line.extend_from_slice(available);
                    consumed = available.len();
                }
            }

            if consumed > 0 {
                reader.consume(consumed);
            }

            if at_eof {
                if !line.is_empty() {
                    write_answer(
                        &mut writer,
                        &self.server,
                        &self.caller,
                        &line,
                        &mut answered,
                    )
                    .await?;
                }
                return Ok(answered);
            }

            if complete {
                let frame = trim_carriage_return(&line);
                if !frame.is_empty() {
                    write_answer(
                        &mut writer,
                        &self.server,
                        &self.caller,
                        frame,
                        &mut answered,
                    )
                    .await?;
                }
                line.clear();
            } else if line.len() > MAX_STDIO_FRAME_BYTES {
                return Err(McpError::transport(format!(
                    "a stdio frame exceeded {MAX_STDIO_FRAME_BYTES} bytes"
                )));
            }
        }
    }

    /// Serves this process's own stdin and stdout.
    pub async fn serve_stdio(&self) -> McpResult<usize> {
        let reader = BufReader::new(tokio::io::stdin());
        let writer = tokio::io::stdout();
        self.run(reader, writer).await
    }
}

impl std::fmt::Debug for AcpMcpStdioBridge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AcpMcpStdioBridge")
            .field("caller", &self.caller)
            .finish_non_exhaustive()
    }
}

/// Answers one frame, writing a single JSON line when the request expects a response.
async fn write_answer<W>(
    writer: &mut W,
    server: &McpServer,
    caller: &McpCallerContext,
    frame: &[u8],
    answered: &mut usize,
) -> McpResult<()>
where
    W: AsyncWrite + Unpin,
{
    let Some(response) = server.handle_bytes(frame, caller).await else {
        return Ok(());
    };
    let mut encoded = serde_json::to_vec(&response)?;
    encoded.push(b'\n');
    writer
        .write_all(&encoded)
        .await
        .map_err(|error| McpError::transport(error.to_string()))?;
    writer
        .flush()
        .await
        .map_err(|error| McpError::transport(error.to_string()))?;
    *answered += 1;
    Ok(())
}

/// Trims the `\r` a Windows peer sends before `\n`.
fn trim_carriage_return(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}
