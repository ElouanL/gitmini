#!/usr/bin/env node
// PERF-05 (B12): size of the stripped `release-perf` executable (embedded frontend, system WebView excluded).
//
// Usage: node scripts/check-binary-size.mjs <binary> [--max-mb 15] [--results tests/perf/results/size.json]
//
// One MB is 10^6 bytes (02: "Mo" and "Mio"). The result is written in the common format
// (tests/perf/lib/results.mjs) that `tests/perf/report.mjs` merges. Exit codes: 0 below the limit,
// 1 above it, 2 usage error (binary not found, bad option).
import { statSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { MB } from '../tests/perf/lib/budgets.mjs';
import { makeResult, osName, resultsDir, writeResultsFile } from '../tests/perf/lib/results.mjs';

export function checkSize(binary, { maxMb = 15, results } = {}) {
  const size = statSync(binary).size;
  const valueMb = size / MB;
  const result = makeResult({
    id: 'PERF-05',
    value: valueMb,
    os: osName(),
    limitOverride: maxMb,
    note: `${size} bytes (${binary}) ; Mo = 10^6 bytes`,
  });
  if (results) writeResultsFile(results, [result], { tool: 'check-binary-size.mjs' });
  return { size, valueMb, result, ok: result.status !== 'fail' };
}

const USAGE = 'usage : node scripts/check-binary-size.mjs <binaire> [--max-mb 15] '
  + '[--results tests/perf/results/size.json]';

function usageError(message) {
  console.error(message);
  process.exit(2);
}

function parseCli(argv) {
  let parsed;
  try {
    parsed = parseArgs({
      args: argv,
      options: {
        'max-mb': { type: 'string', default: '15' },
        results: { type: 'string' },
        help: { type: 'boolean', short: 'h', default: false },
      },
      allowPositionals: true,
    });
  } catch (e) {
    return usageError(`check-binary-size : ${e.message}`);
  }
  const { values, positionals } = parsed;
  if (values.help || positionals.length !== 1) {
    console.error(USAGE);
    process.exit(values.help ? 0 : 2);
  }
  const maxMb = Number(values['max-mb']);
  if (!Number.isFinite(maxMb) || maxMb <= 0) {
    return usageError(`check-binary-size : --max-mb invalide (« ${values['max-mb']} »)`);
  }
  return {
    binary: resolve(positionals[0]),
    maxMb,
    results: resolve(values.results ?? join(resultsDir(), 'size.json')),
  };
}

function main() {
  const { binary, maxMb, results } = parseCli(process.argv.slice(2));
  let report;
  try {
    report = checkSize(binary, { maxMb, results });
  } catch (e) {
    return usageError(
      `check-binary-size : ${binary} unreadable (${e.code ?? e.message}). `
        + 'Build it : cargo tauri build --features e2e --no-bundle -- --profile release-perf',
    );
  }
  const line = `PERF-05 (B12) : ${binary} = ${report.valueMb.toFixed(2)} Mo (limite < ${maxMb} Mo)`;
  if (report.ok) {
    console.log(`${line} : OK`);
    return;
  }
  console.error(
    `${line} EXCEEDED. Check that the binary is stripped and the initial frontend JS is under 150 KB gzipped.`,
  );
  process.exit(1);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
