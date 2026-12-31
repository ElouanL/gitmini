import { test } from 'node:test';
import assert from 'node:assert/strict';
import { check, readAllowed, satisfies } from './ci-license-check.mjs';

const DENY_TOML = `
[advisories]
ignore = ["RUSTSEC-0000-0000"]

[licenses]
unused-allowed-license = "warn"
allow = [
  "MIT",
  "Apache-2.0 WITH LLVM-exception",
  "BSD-3-Clause", # comment
]

[bans]
allow = ["not-a-license"]
`;

test('the allowed licenses are read from the [licenses] section of deny.toml, without their exceptions', () => {
  assert.deepEqual([...readAllowed(DENY_TOML)].sort(), ['Apache-2.0', 'BSD-3-Clause', 'MIT']);
  assert.throws(() => readAllowed('[bans]\nallow = ["x"]\n'), /not found/);
});

test('SPDX expressions: OR needs one allowed term, AND needs all of them, WITH and + are tolerated', () => {
  const allowed = new Set(['MIT', 'Apache-2.0']);
  const verdicts = [
    ['MIT', true],
    ['GPL-3.0-only', false],
    ['MIT OR GPL-3.0-only', true],
    ['GPL-3.0-only OR MIT', true],
    ['GPL-3.0-only OR LGPL-2.1-only', false],
    ['MIT AND Apache-2.0', true],
    ['MIT AND GPL-3.0-only', false],
    ['(MIT OR GPL-3.0-only) AND Apache-2.0', true],
    ['MIT AND (GPL-3.0-only OR LGPL-2.1-only)', false],
    ['Apache-2.0 WITH LLVM-exception', true],
    ['GPL-3.0-only or Apache-2.0', true],
    ['MIT+', true],
    ['', false],
  ];
  for (const [expression, expected] of verdicts) {
    assert.equal(satisfies(expression, allowed), expected, expression);
  }
});

test('check counts every package version and reports those outside the allowlist', () => {
  const allowed = new Set(['MIT']);
  const listing = {
    first: { MIT: [{ name: 'a', versions: ['1.0.0', '1.1.0'] }], 'GPL-3.0-only': [{ name: 'b', versions: ['2.0.0'] }] },
    second: { 'MIT OR GPL-3.0-only': [{ name: 'c' }], Unknown: [{ name: 'd', versions: [] }] },
  };
  const result = check(['first', 'second'], allowed, (dir) => listing[dir]);
  assert.equal(result.count, 4);
  assert.deepEqual(result.violations, ['b@2.0.0 : GPL-3.0-only', 'd@ : Unknown']);
});
