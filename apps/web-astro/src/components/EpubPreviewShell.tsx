import { useState } from "react";

interface EpubPreviewRequest {
  readonly src: string | null;
  readonly title: string | null;
}

function readEpubPreviewRequest(): EpubPreviewRequest {
  if (typeof window === "undefined") return { src: null, title: null };
  const params = new URLSearchParams(window.location.search);
  return { src: params.get("src"), title: params.get("title") };
}

/**
 * Static-shell stand-in for the EPUB preview entry: it mirrors the upstream
 * `epub-preview.html` container and query contract (`?src=`, `?title=`) until
 * the full renderer ports in a later phase.
 */
export default function EpubPreviewShell() {
  const [request] = useState<EpubPreviewRequest>(readEpubPreviewRequest);

  if (!request.src) {
    return <p className="text-muted-foreground p-4 text-sm">The file is unavailable.</p>;
  }

  return (
    <div className="text-muted-foreground flex min-h-0 flex-1 flex-col items-center justify-center gap-2 p-6 text-center text-sm">
      <p className="text-foreground font-medium">{request.title ?? "EPUB preview"}</p>
      <p className="max-w-full truncate font-mono text-xs">{request.src}</p>
      <p>The EPUB renderer mounts in a later phase of the Tauri migration.</p>
    </div>
  );
}
