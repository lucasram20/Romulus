const REDACTED = "[REDACTED]";

const SENSITIVE_FLAGS = new Set([
  "--token",
  "--api-key",
  "--apikey",
  "--password",
  "--passwd",
  "--secret",
  "--auth",
  "--bearer",
  "--key",
  "--access-token",
  "--refresh-token",
  "--client-secret",
  "--private-key",
]);

const SENSITIVE_KEY_PATTERN =
  /(?:TOKEN|SECRET|PASSWORD|PASSWD|API_KEY|APIKEY|AUTH|COOKIE|PRIVATE_KEY|CREDENTIAL)/i;

const TOKEN_PREFIX_PATTERN =
  /\b(?:sk-[A-Za-z0-9_-]{8,}|ghp_[A-Za-z0-9]{10,}|gho_[A-Za-z0-9]{10,}|github_pat_[A-Za-z0-9_]{10,}|xox[bp]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{20,}|AKIA[0-9A-Z]{16}|phc_[A-Za-z0-9]{10,})\b/g;

function redactUrlCredentials(token: string): string {
  return token.replace(
    /([a-zA-Z][a-zA-Z0-9+.-]*:\/\/)([^/\s:@]+):([^/\s@]+)@/g,
    `$1$2:${REDACTED}@`,
  );
}

function redactToken(token: string): string {
  const urlRedacted = redactUrlCredentials(token);
  const eqIndex = urlRedacted.indexOf("=");
  if (eqIndex > 0) {
    const key = urlRedacted.slice(0, eqIndex);
    const normalizedKey = key.toLowerCase();
    if (
      SENSITIVE_FLAGS.has(normalizedKey) ||
      (!key.startsWith("-") && SENSITIVE_KEY_PATTERN.test(key)) ||
      (key.startsWith("--") && SENSITIVE_KEY_PATTERN.test(key))
    ) {
      return `${key}=${REDACTED}`;
    }
  }
  return urlRedacted.replace(TOKEN_PREFIX_PATTERN, REDACTED);
}

/** Redacts sensitive flags, env secrets, bearer tokens, URL passwords, and known API keys. */
export function redactProcessCommand(command: string): string {
  if (!command) return command;
  const parts = command.split(/(\s+)/);
  let redactNext = false;
  let afterAuthorizationHeader = false;

  for (let index = 0; index < parts.length; index += 1) {
    const part = parts[index];
    if (part === undefined || /^\s+$/.test(part) || part === "") continue;

    if (redactNext) {
      parts[index] = REDACTED;
      redactNext = false;
      afterAuthorizationHeader = false;
      continue;
    }

    const lower = part.toLowerCase();
    if (afterAuthorizationHeader) {
      if (lower === "bearer" || lower === "basic" || lower === "token") {
        redactNext = true;
      } else {
        parts[index] = REDACTED;
      }
      afterAuthorizationHeader = false;
      continue;
    }

    if (lower === "authorization:") {
      afterAuthorizationHeader = true;
      continue;
    }

    if (lower === "bearer") {
      redactNext = true;
      continue;
    }

    if (SENSITIVE_FLAGS.has(lower)) {
      redactNext = true;
      continue;
    }

    parts[index] = redactToken(part);
  }

  return parts.join("");
}
