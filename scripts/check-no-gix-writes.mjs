#!/usr/bin/env node
// Checks that "any mutation of the repository passes through `write::runner` (no gix writing call outside `read/`)".
//
//   node scripts/check-no-gix-writes.mjs [--root <directory>] [--json]
//   node --test scripts/check-no-gix-writes.test.mjs
//
// The script walks the Rust sources of `crates/gitmini-core/src` and `src-tauri/src` (excluding
// `crates/gitmini-core/src/read/`, the only module allowed to touch gix, and only to read) and rejects any
// **writing** gix API: creating or editing refs, writing objects, index or config, checkout, init / clone / fetch.
// Comments, strings (including raw strings), character literals and `#[cfg(test)] mod ...` modules are ignored:
// only production code counts.
//
// Allowlist: `ALLOWLIST` below. One entry = one file, one rule and a reason, **in writing**. It is empty: every
// write goes through the git CLI. An entry that no longer matches anything is itself an error (stale list).
// Exit codes: 0 nothing to report, 1 violations, 2 usage error.
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

/** Folders of sources to browse (relating to the root of the repository). */
const SCAN_ROOTS = ['crates/gitmini-core/src', 'src-tauri/src'];

/** Exempt files: the gix reading lives here (and nowhere else). */
export const EXEMPT_DIRS = ['crates/gitmini-core/src/read'];

/**
 * Rules: stable identifier (used by the allowlist), pattern, and what it protects. The patterns are applied to
 * code that `stripRust` has already rid of its comments and strings.
 */
export const RULES = [
  { id: 'edit_reference', re: /\.edit_references?\s*\(/, why: "refs Edition (Repository::edit_reference[s])" },
  {
    id: 'ref_transaction',
    re: /\brefs\s*\.\s*transaction\s*\(|\bRefEdit\b|\bPreviousValue\b/,
    why: 'transaction de refs (gix_ref)',
  },
  { id: 'create_reference', re: /\.reference\s*\(/, why: "creation of ref (Repository::reference)" },
  { id: 'tag', re: /\.tag(_reference|_annotated)?\s*\(/, why: "(Repository::tag[_reference])" },
  { id: 'write_object', re: /\.write_(object|blob|blob_stream|buf|tree)\s*\(/, why: "object writing in the database" },
  { id: 'commit', re: /\.commit(_as)?\s*\(/, why: "creation of commit (Repository::commit[_as])" },
  { id: 'index_write', re: /index::File::write|\.write_changes\s*\(|\.write_to\s*\(/, why: "Writing index" },
  {
    id: 'checkout',
    re: /worktree::state::checkout|\bgix_worktree_state\b|\.checkout\s*\(/,
    why: "checkout of the worktree",
  },
  {
    id: 'init_clone_fetch',
    re: /\bgix::(init|init_bare|clone)\b|\bPrepareFetch\b|\bPrepareCheckout\b|\.fetch_only\s*\(/,
    why: 'init / clone / fetch par gix',
  },
  {
    id: 'config_write',
    re: /\.config_snapshot_mut\s*\(|\.set_raw_value\w*\s*\(|\.append_raw_value\w*\s*\(|\.set_subsection_value\s*\(/,
    why: "Writing the configuration",
  },
  { id: 'lock', re: /\bgix::lock\b|\bgix_lock\b/, why: "git lock files (never created by gitmini)" },
];

/**
 * Accepted exceptions: `{ file, rule, reason }` (root path, `/` as separator).
 * @type {{file: string, rule: string, reason: string}[]}
 */
export const ALLOWLIST = [];

const blank = (text) => text.replace(/[^\n]/g, ' ');
const isWordChar = (c) => /[A-Za-z0-9_]/.test(c ?? '');
const RAW_STRING_START = /^b?r(#*)"/;
// Character literal ('x', '\n', '\u{1F600}'); anything else starting with a quote is a lifetime ('a).
const CHAR_LITERAL = /^'(\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'/;

function lineCommentEnd(src, i) {
  const newline = src.indexOf('\n', i);
  return newline < 0 ? src.length : newline;
}

/** Block comments nest in Rust. */
function blockCommentEnd(src, i) {
  let depth = 1;
  let j = i + 2;
  while (j < src.length && depth > 0) {
    const pair = src.slice(j, j + 2);
    if (pair === '/*') {
      depth++;
      j += 2;
    } else if (pair === '*/') {
      depth--;
      j += 2;
    } else {
      j++;
    }
  }
  return j;
}

/** Raw strings: r"...", r#"..."#, br"...". Returns -1 when `i` does not start one. */
function rawStringEnd(src, i) {
  if (src[i] !== 'r' && src[i] !== 'b') return -1;
  const m = RAW_STRING_START.exec(src.slice(i, i + 12));
  if (!m || isWordChar(src[i - 1])) return -1;
  const close = `"${m[1]}`;
  const end = src.indexOf(close, i + m[0].length);
  return end < 0 ? src.length : end + close.length;
}

function stringEnd(src, i) {
  let j = src[i] === 'b' ? i + 2 : i + 1;
  while (j < src.length && src[j] !== '"') j += src[j] === '\\' ? 2 : 1;
  return Math.min(j + 1, src.length);
}

function charLiteralEnd(src, i) {
  const m = CHAR_LITERAL.exec(src.slice(i, i + 14));
  return m ? i + m[0].length : i;
}

/** End (exclusive) of the comment, string or character literal starting at `i`; `i` itself when it is plain code. */
function literalEnd(src, i) {
  const c = src[i];
  const pair = src.slice(i, i + 2);
  if (pair === '//') return lineCommentEnd(src, i);
  if (pair === '/*') return blockCommentEnd(src, i);
  const raw = rawStringEnd(src, i);
  if (raw >= 0) return raw;
  if (c === '"' || (pair === 'b"' && !isWordChar(src[i - 1]))) return stringEnd(src, i);
  return c === "'" ? charLiteralEnd(src, i) : i;
}

/** Replaces comments, strings and character literals with spaces (line jumps are kept). */
export function stripRust(src) {
  let out = '';
  let i = 0;
  while (i < src.length) {
    const end = literalEnd(src, i);
    if (end > i) {
      out += blank(src.slice(i, end));
      i = end;
    } else {
      out += src[i];
      i++;
    }
  }
  return out;
}

/** Removes `#[cfg(test)] mod x { … }` modules from a text already passed by `stripRust` (balanced accolades). */
export function stripTestModules(stripped) {
  const re = /#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{/g;
  let out = stripped;
  for (;;) {
    re.lastIndex = 0;
    const m = re.exec(out);
    if (!m) return out;
    let depth = 1;
    let j = m.index + m[0].length;
    while (j < out.length && depth > 0) {
      if (out[j] === '{') depth++;
      else if (out[j] === '}') depth--;
      j++;
    }
    out = out.slice(0, m.index) + out.slice(m.index, j).replace(/[^\n]/g, ' ') + out.slice(j);
  }
}

function* rustFiles(dir) {
  if (!existsSync(dir)) return;
  for (const name of readdirSync(dir).sort()) {
    const p = join(dir, name);
    const st = statSync(p);
    if (st.isDirectory()) yield* rustFiles(p);
    else if (name.endsWith('.rs')) yield p;
  }
}

const slash = (p) => p.split(sep).join('/');

/**
 * Search for gix scripts in `root`. Returns `{ violations, staleAllowlist }`:
 * `violations` = `{ file, line, rule, why, text }`, `staleAllowlist` = Allowlist entries that no longer serve.
 */
export function findViolations(root, { allowlist = ALLOWLIST, scanRoots = SCAN_ROOTS, exemptDirs = EXEMPT_DIRS } = {}) {
  const violations = [];
  const used = new Set();
  for (const scanRoot of scanRoots) {
    for (const abs of rustFiles(join(root, scanRoot))) {
      const file = slash(relative(root, abs));
      if (exemptDirs.some((d) => file === d || file.startsWith(`${d}/`))) continue;
      const original = readFileSync(abs, 'utf8').split('\n');
      const code = stripTestModules(stripRust(readFileSync(abs, 'utf8'))).split('\n');
      code.forEach((line, idx) => {
        for (const rule of RULES) {
          if (!rule.re.test(line)) continue;
          const allowedAt = allowlist.findIndex((a) => a.file === file && a.rule === rule.id);
          if (allowedAt >= 0) {
            used.add(allowedAt);
            continue;
          }
          violations.push({ file, line: idx + 1, rule: rule.id, why: rule.why, text: (original[idx] ?? '').trim() });
        }
      });
    }
  }
  const staleAllowlist = allowlist.filter((_, i) => !used.has(i));
  return { violations, staleAllowlist };
}

const USAGE = 'usage : node scripts/check-no-gix-writes.mjs [--root <dossier>] [--json]';

/** Parses the command line into `{ json, root }`, or `{ error }` holding the message to print. */
function parseCli(argv, defaultRoot) {
  const cli = { json: false, root: defaultRoot };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--json') {
      cli.json = true;
      continue;
    }
    if (a !== '--root') return { error: `option unknown : ${a}\n${USAGE}` };
    if (i + 1 >= argv.length) return { error: '--root expects a value' };
    i += 1;
    cli.root = resolve(argv[i]);
  }
  return cli;
}

/** Testable input point: Returns the output code. */
export function run(argv, { root, out = console.log, err = console.error } = {}) {
  const cli = parseCli(argv, root);
  if (cli.error) {
    err(cli.error);
    return 2;
  }
  const { violations, staleAllowlist } = findViolations(cli.root);
  if (cli.json) {
    out(JSON.stringify({ violations, staleAllowlist }, null, 2));
  } else {
    for (const v of violations) err(`${v.file}:${v.line}  [${v.rule}] ${v.why} : ${v.text}`);
    for (const a of staleAllowlist) {
      err(`expiredallowlist: ${a.file} [${a.rule}] (${a.reason}) no longer corresponds to anything`);
    }
    if (!violations.length && !staleAllowlist.length) out("ok no writing gix out of crates/gitmini-core/src/read/");
  }
  return violations.length || staleAllowlist.length ? 1 : 0;
}

const here = fileURLToPath(import.meta.url);
if (process.argv[1] && resolve(process.argv[1]) === here) {
  process.exit(run(process.argv.slice(2), { root: resolve(fileURLToPath(new URL('..', import.meta.url))) }));
}
