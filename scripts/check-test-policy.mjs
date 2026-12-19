#!/usr/bin/env node
// Source-based checks do not depend on private design documents.
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';

const root = fileURLToPath(new URL('../', import.meta.url));
const conditionalSkips = new Set([
  'tests/perf/perf.e2e.ts',
  'tests/e2e/helpers/runners.test.ts',
  'tests/e2e/selftest/specs/st-06.linear.e2e.ts',
  'tests/e2e/selftest/specs/st-07.linear.e2e.ts',
  'tests/e2e/specs/ui-12.empty.e2e.ts',
]);

const QUARANTINE_ISSUE = /https:\/\/github\.com\/[^/\s]+\/[^/\s]+\/issues\/\d+|#\d+/;
const FOCUSED = /^(?:(?:it|test|describe)(?:\.[\w]+)*\.only|fit|fdescribe)$/;
// Playwright adds `.fixme`, `testInfo.skip()` and `test.info().skip()`.
const SKIP_PATTERNS = [
  /^(?:it|test|describe)(?:\.[\w]+)*\.(?:skip|fixme)$/,
  /^(?:xit|xtest|xdescribe|this\.skip|ctx\.skip|t\.skip)$/,
  /^(?:testInfo|test\.info\(\))\.(?:skip|fixme)$/,
];
// `test.fail()` hides a regression behind an expected failure.
const EXPECTED_FAILURE = /^(?:it|test|describe)(?:\.[\w]+)*\.fail$|^(?:testInfo|test\.info\(\))\.fail$/;

/** The rules broken by a call to `name`, in report order. */
function callViolations(name, file) {
  const rules = [];
  if (FOCUSED.test(name)) rules.push('focused tests are forbidden');
  const skipped = SKIP_PATTERNS.some((re) => re.test(name));
  if (skipped && !conditionalSkips.has(file)) rules.push('skipped tests are forbidden');
  if (EXPECTED_FAILURE.test(name)) rules.push('expected-failure tests are forbidden');
  return rules;
}

/** No retries in the harnesses (an unstable test is a bug): `retries: 0` only. */
function isRetriesOverride(node, ast) {
  return ts.isPropertyAssignment(node)
    && node.name.getText(ast) === 'retries'
    && node.initializer.getText(ast) !== '0';
}

function inspectTypeScript(file, source, add) {
  const ast = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true);
  const checkRetries = file.startsWith('tests/');
  const visit = (node) => {
    if (ts.isCallExpression(node)) {
      for (const rule of callViolations(node.expression.getText(ast), file)) add(node.getStart(ast), rule);
    }
    if (checkRetries && isRetriesOverride(node, ast)) add(node.getStart(ast), 'test retries are forbidden');
    ts.forEachChild(node, visit);
  };
  visit(ast);
}

function inspectRust(source, add) {
  // Attributes are code; mentions inside prose or string examples do not count.
  for (const match of source.matchAll(/^\s*#\[\s*ignore\b([^\]]*)\]/gm)) {
    if (!/^\s*=\s*"perf:/.test(match[1])) {
      add(match.index, 'ignored Rust test must be an explicitly invoked performance test');
    }
  }
}

export function inspectSource(file, source) {
  const violations = [];
  const add = (position, rule) => violations.push({ file, line: source.slice(0, position).split('\n').length, rule });
  for (const match of source.matchAll(/@quarantine\b([^\n]*)/g)) {
    if (!QUARANTINE_ISSUE.test(match[1])) add(match.index, 'quarantine requires an issue link');
  }
  if (file.endsWith('.rs')) inspectRust(source, add);
  else inspectTypeScript(file, source, add);
  return violations;
}

const IGNORED_DIRECTORIES = new Set([
  'node_modules', 'target', '.git', 'artifacts', '.artifacts', 'test-results', 'playwright-report', 'generated',
]);
const SOURCE_FILE = /\.(?:rs|ts|mjs)$/;

function walk(directory) {
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    if (IGNORED_DIRECTORIES.has(entry.name)) return [];
    const path = join(directory, entry.name);
    if (entry.isDirectory()) return walk(path);
    return SOURCE_FILE.test(entry.name) ? [path] : [];
  });
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const failures = ['src', 'crates', 'src-tauri', 'tests'].flatMap((dir) => walk(join(root, dir)))
    .flatMap((file) => {
      const name = relative(root, file).replaceAll('\\', '/');
      return inspectSource(name, readFileSync(file, 'utf8'));
    });
  for (const { file, line, rule } of failures) console.error(`${file}:${line}: ${rule}`);
  if (failures.length) process.exitCode = 1;
  else console.log('Test policy passed: no focused tests, undocumented skips, or untracked quarantines.');
}
