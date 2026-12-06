import { useMemo } from "react";

import { useI18n } from "~/i18n/I18nProvider";

/** Static unified-diff renderer for the thread diff drawer with draft attachment support. */

export interface DiffLine {
  readonly kind: "add" | "del" | "context" | "meta";
  readonly text: string;
}

export interface DiffFile {
  readonly path: string;
  readonly lines: ReadonlyArray<DiffLine>;
}

/** Mutable builder shape; `DiffFile` exposes the same lines as a readonly view. */
interface DraftDiffFile {
  path: string;
  readonly lines: Array<DiffLine>;
}

/** Parses unified diff text (`git diff` output) into per-file line rows. */
export function parseUnifiedDiff(diffText: string): Array<DiffFile> {
  const files: Array<DraftDiffFile> = [];
  const textLines = diffText.split("\n");
  let current: DraftDiffFile | null = null;
  let inHunk = false;

  for (const [index, line] of textLines.entries()) {
    // A trailing newline ends the text; it is not an empty content row.
    if (line === "" && index === textLines.length - 1) continue;

    if (line.startsWith("diff --git ")) {
      current = { path: diffPathFromGitLine(line), lines: [] };
      files.push(current);
      inHunk = false;
      continue;
    }
    if (line.startsWith("--- ")) {
      // A section can start without a `diff --git` line; `+++` names the file.
      if (current === null) {
        current = { path: "", lines: [] };
        files.push(current);
      }
      inHunk = false;
      continue;
    }
    if (line.startsWith("+++ ")) {
      const path = diffPathFromFileHeader(line);
      if (current === null) {
        current = { path, lines: [] };
        files.push(current);
      } else if (current.path === "") {
        current.path = path;
      }
      continue;
    }
    if (current === null) continue;

    if (line.startsWith("@@")) {
      inHunk = true;
      current.lines.push({ kind: "meta", text: line });
    } else if (!inHunk) {
      // `index`, mode, and rename lines sit between the file header and the
      // first hunk; they describe the file rather than its content.
      current.lines.push({ kind: "meta", text: line });
    } else if (line.startsWith("+")) {
      current.lines.push({ kind: "add", text: line.slice(1) });
    } else if (line.startsWith("-")) {
      current.lines.push({ kind: "del", text: line.slice(1) });
    } else {
      current.lines.push({ kind: "context", text: line.startsWith(" ") ? line.slice(1) : line });
    }
  }
  return files;
}

function diffPathFromGitLine(line: string): string {
  const match = /^diff --git a\/(.+?) b\/(.+)$/.exec(line);
  return match?.[2] ?? "";
}

function diffPathFromFileHeader(line: string): string {
  const path = (line.slice(4).split("\t")[0] ?? "").trim();
  return path.startsWith("a/") || path.startsWith("b/") ? path.slice(2) : path;
}

export function diffStats(files: ReadonlyArray<DiffFile>): {
  additions: number;
  deletions: number;
} {
  let additions = 0;
  let deletions = 0;
  for (const file of files) {
    for (const line of file.lines) {
      if (line.kind === "add") additions += 1;
      else if (line.kind === "del") deletions += 1;
    }
  }
  return { additions, deletions };
}

const LINE_CLASS: Record<DiffLine["kind"], string> = {
  add: "bg-emerald-500/10 text-emerald-900 dark:text-emerald-200",
  del: "bg-rose-500/10 text-rose-900 dark:text-rose-200",
  context: "",
  meta: "text-muted-foreground",
};

const LINE_PREFIX: Record<DiffLine["kind"], string> = {
  add: "+",
  del: "-",
  context: " ",
  meta: "",
};

function keyedLines(
  filePath: string,
  lines: ReadonlyArray<DiffLine>,
): Array<{ readonly key: string; readonly line: DiffLine }> {
  const counts = new Map<string, number>();
  return lines.map((line) => {
    const signature = `${filePath}:${line.kind}:${line.text}`;
    const seen = (counts.get(signature) ?? 0) + 1;
    counts.set(signature, seen);
    return { key: `${signature}#${seen}`, line };
  });
}

export function DiffPanel({
  diffText,
  className,
  onAddFileToDraft,
}: {
  readonly diffText: string;
  readonly className?: string;
  readonly onAddFileToDraft?: (filePath: string) => void;
}) {
  const { t } = useI18n();
  const files = useMemo(() => parseUnifiedDiff(diffText), [diffText]);
  const stats = useMemo(() => diffStats(files), [files]);

  if (files.length === 0) {
    return <p className={className}>No changes.</p>;
  }

  return (
    <div className={className}>
      <p className="text-muted-foreground mb-2 text-xs">
        {stats.additions} additions, {stats.deletions} deletions across {files.length} file(s)
      </p>
      <div className="flex flex-col gap-3">
        {files.map((file) => (
          <section
            key={file.path}
            className="border-border bg-card overflow-hidden rounded-lg border"
          >
            <div className="border-border bg-muted/40 flex items-center justify-between gap-2 border-b px-3 py-1.5">
              <h3 className="truncate font-mono text-xs">{file.path}</h3>
              {onAddFileToDraft !== undefined && file.path.trim() !== "" && (
                <button
                  type="button"
                  onClick={() => onAddFileToDraft(file.path)}
                  className="border-border bg-background hover:bg-accent shrink-0 rounded border px-2 py-0.5 text-xs font-medium"
                >
                  {t("diff.addToDraft")}
                </button>
              )}
            </div>
            <pre className="overflow-x-auto p-0 font-mono text-xs leading-5">
              {keyedLines(file.path, file.lines).map(({ key, line }) => (
                <div key={key} className={`px-3 ${LINE_CLASS[line.kind]}`}>
                  {LINE_PREFIX[line.kind]}
                  {line.text}
                </div>
              ))}
            </pre>
          </section>
        ))}
      </div>
    </div>
  );
}
