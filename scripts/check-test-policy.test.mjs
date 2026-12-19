import { test } from 'node:test';
import assert from 'node:assert/strict';
import { inspectSource } from './check-test-policy.mjs';

const SPEC = 'tests/playwright/specs/a.spec.ts';
const PLAYWRIGHT_CONFIG = 'tests/playwright/playwright.config.ts';

// Source snippets the policy judges, as data: [file, source, expected number of violations].
const FOCUS_AND_SKIPS = [
  ['src/a.test.ts', 'it.concurrent.only("case", () => {});', 1],
  ['src/a.test.ts', 'describe.skip("suite", () => {});', 1],
  ['src/a.test.ts', 'const example = "it.only()"; // describe.skip()', 0],
];
const PLAYWRIGHT = [
  [SPEC, 'test.only("a", async () => {});', 1],
  [SPEC, 'test.describe.only("a", () => {});', 1],
  [SPEC, 'test.describe.parallel.only("a", () => {});', 1],
  [SPEC, 'test.skip("a", async () => {});', 1],
  [SPEC, 'test.fixme("a", async () => {});', 1],
  [SPEC, 'test("a", async () => { test.skip(process.platform === "win32", "linux only"); });', 1],
  [SPEC, 'test("a", async ({}, testInfo) => { testInfo.skip(); });', 1],
  [SPEC, 'test("a", async () => { test.info().fixme(); });', 1],
  [SPEC, 'test("a", async () => { test.fail(); });', 1],
  [SPEC, 'test.describe.configure({ retries: 2 });', 1],
  [PLAYWRIGHT_CONFIG, 'export default { retries: process.env.CI ? 2 : 0 };', 1],
  [PLAYWRIGHT_CONFIG, 'export default { retries: 0, forbidOnly: true };', 0],
  [SPEC, 'test.use({ scenario: { fixture: "linear" } }); test.describe("a", () => { test("b", async () => {}); });', 0],
];

test('focus and skips in executable test calls fail, examples in strings do not', () => {
  for (const [file, source, expected] of FOCUS_AND_SKIPS) {
    assert.equal(inspectSource(file, source).length, expected, source);
  }
});
test('only known conditional performance and harness skips are allowed', () => {
  assert.equal(inspectSource('tests/perf/perf.e2e.ts', 'ctx.skip();').length, 0);
  assert.equal(inspectSource('tests/e2e/specs/new.e2e.ts', 'this.skip();').length, 1);
});
test('Playwright focus, fixme, expected failures and retries are rejected, plain tests are not', () => {
  for (const [file, source, expected] of PLAYWRIGHT) {
    assert.equal(inspectSource(file, source).length, expected, source);
  }
  assert.equal(inspectSource('src/lib/ipc/retry.ts', 'export const policy = { retries: 3 };').length, 0, 'retries are only forbidden in tests/');
});
test('ignored Rust tests and quarantines require explicit provenance', () => {
  assert.equal(inspectSource('crates/a.rs', '#[ignore]\nfn test() {}').length, 1);
  assert.equal(inspectSource('crates/a.rs', '#[ignore = "perf: cargo test --release -- --ignored perf_"]\nfn perf_a() {}').length, 0);
  assert.equal(inspectSource('src/a.test.ts', '// @quarantine').length, 1);
  assert.equal(inspectSource('src/a.test.ts', '// @quarantine #123').length, 0);
});
