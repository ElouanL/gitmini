import { createHash, generateKeyPairSync, randomBytes, sign } from 'node:crypto';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  artifactNames, compareVersions, configuration, shouldWriteBeta, publicKey, releaseVersion, replaceSignature, resignAll,
  verifySignature, validateManifest,
} from './updater-release.mjs';

// What `validateManifest` expects of a release built from tag v0.1.0 of test/gitmini.
const expected = (pubkey) => ({ version: '0.1.0', pubkey, repo: 'test/gitmini', tag: 'v0.1.0' });

function signer() {
  const pair = generateKeyPairSync('ed25519');
  const id = randomBytes(8);
  const key = pair.publicKey.export({ format: 'der', type: 'spki' }).subarray(-32);
  const pubkey = Buffer.from(`untrusted comment: test key\n${Buffer.concat([Buffer.from('Ed'), id, key]).toString('base64')}\n`).toString('base64');
  return { pubkey, sign(bytes, version = '0.1.0') {
    const sig = sign(null, createHash('blake2b512').update(bytes).digest(), pair.privateKey);
    const comment = 'timestamp:0\tfile:test\tprehashed' + (version === null ? '' : `\tversion:${version}`);
    const global = sign(null, Buffer.concat([sig, Buffer.from(comment)]), pair.privateKey);
    return Buffer.from(`untrusted comment: test signature\n${Buffer.concat([Buffer.from('ED'), id, sig]).toString('base64')}\ntrusted comment: ${comment}\n${global.toString('base64')}\n`).toString('base64');
  } };
}

test('configuration is inactive by default and composes with Windows signing settings', () => {
  const existing = { bundle: { windows: { certificateThumbprint: 'test' } }, plugins: { dialog: {} } };
  assert.equal(configuration({}, existing).enabled, false);
  const { pubkey } = signer();
  const env = { GITMINI_UPDATER_ENDPOINT: 'https://github.com/test/gitmini/releases/latest/download/latest.json', GITMINI_UPDATER_PUBKEY: pubkey, HAS_UPDATER_KEY: 'true' };
  const result = configuration(env, existing);
  assert.equal(result.enabled, true);
  assert.equal(result.config.plugins.updater.requireSignedVersion, true);
  assert.deepEqual(result.config.bundle.windows, existing.bundle.windows);
  assert.deepEqual(result.config.plugins.dialog, {});
  assert.equal(configuration({ ...env, ALLOW_UNSIGNED: 'true' }).enabled, true);
  assert.throws(() => configuration({ ...env, ALLOW_UNSIGNED: 'true', HAS_UPDATER_KEY: 'false' }), /PRIVATE_KEY/);
  assert.throws(() => configuration({ ...env, HAS_UPDATER_KEY: 'false' }), /PRIVATE_KEY/);
  assert.throws(() => configuration({ GITMINI_UPDATER_ENDPOINT: env.GITMINI_UPDATER_ENDPOINT }), /both/);
  assert.throws(() => configuration({ ...env, GITMINI_UPDATER_ENDPOINT: 'http://example.com' }), /HTTPS/);
  assert.throws(() => configuration({ ...env, GITMINI_UPDATER_PUBKEY: 'invalid' }));
});

test('Minisign verification rejects tampering, wrong keys and altered trusted comments', () => {
  const key = signer();
  const bytes = Buffer.from('signed updater artifact');
  const signature = key.sign(bytes);
  assert.equal(publicKey(key.pubkey).length, 42);
  verifySignature(bytes, signature, key.pubkey);
  assert.throws(() => verifySignature(Buffer.from('modified'), signature, key.pubkey), /signature/);
  assert.throws(() => verifySignature(bytes, signature, signer().pubkey), /different public key/);
  const altered = Buffer.from(Buffer.from(signature, 'base64').toString().replace('timestamp:0', 'timestamp:1')).toString('base64');
  assert.throws(() => verifySignature(bytes, altered, key.pubkey), /trusted comment/);
});

test('manifest validates every signed platform and rejects missing, mismatched or foreign assets', () => {
  const dir = mkdtempSync(join(tmpdir(), 'gitmini-updater-test-'));
  try {
    const key = signer();
    const platforms = {};
    for (const [target, suffix] of [['darwin-aarch64', '.app.tar.gz'], ['darwin-x86_64', '.app.tar.gz'], ['windows-x86_64', '.exe'], ['linux-x86_64', '.AppImage']]) {
      const name = target + suffix;
      const bytes = Buffer.from(target);
      const signature = key.sign(bytes);
      writeFileSync(join(dir, name), bytes);
      writeFileSync(join(dir, name + '.sig'), signature + '\n');
      platforms[target] = { url: 'https://github.com/test/gitmini/releases/download/v0.1.0/' + name, signature };
    }
    const manifest = { version: '0.1.0', platforms };
    const check = (m) => validateManifest(m, dir, expected(key.pubkey));
    check(manifest);
    const { 'linux-x86_64': _linux, ...withoutLinux } = platforms;
    check({ ...manifest, platforms: withoutLinux });
    assert.throws(() => check({ ...manifest, version: '0.2.0' }), /version/);
    assert.throws(() => check({ ...manifest, platforms: {} }), /Missing updater platform/);
    assert.throws(() => check({ ...manifest, platforms: { ...platforms, 'linux-x86_64': { ...platforms['linux-x86_64'], url: 'https://example.com/app.AppImage' } } }), /this release/);
    for (const version of ['0.0.1', null]) {
      const signature = key.sign(Buffer.from('windows-x86_64'), version);
      writeFileSync(join(dir, 'windows-x86_64.exe.sig'), signature);
      assert.throws(() => check({ ...manifest, platforms: { ...platforms,
        'windows-x86_64': { ...platforms['windows-x86_64'], signature } } }), /must cover the built version/);
    }
    writeFileSync(join(dir, 'windows-x86_64.exe.sig'), platforms['windows-x86_64'].signature);
    writeFileSync(join(dir, 'windows-x86_64.exe'), 'corrupt');
    assert.throws(() => check(manifest), /signature/);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('manifest verifies installer-specific entries produced by tauri-action, including DEB updates', () => {
  const dir = mkdtempSync(join(tmpdir(), 'gitmini-updater-installers-'));
  try {
    const key = signer();
    const platforms = {};
    for (const [target, installer, suffix] of [
      ['darwin-aarch64', 'app', '.app.tar.gz'],
      ['darwin-x86_64', 'app', '.app.tar.gz'],
      ['windows-x86_64', 'nsis', '.exe'],
      ['linux-x86_64', 'appimage', '.AppImage'],
      ['linux-x86_64', 'deb', '.deb'],
    ]) {
      const name = target + suffix;
      const bytes = Buffer.from(name);
      const signature = key.sign(bytes);
      writeFileSync(join(dir, name), bytes);
      writeFileSync(join(dir, name + '.sig'), signature + '\n');
      const platform = { url: 'https://github.com/test/gitmini/releases/download/v0.1.0/' + name, signature };
      platforms[`${target}-${installer}`] = platform;
      if (installer !== 'deb') platforms[target] = platform;
    }
    const manifest = { version: '0.1.0', platforms };
    const check = (m) => validateManifest(m, dir, expected(key.pubkey));
    check(manifest);
    assert.throws(() => check({ ...manifest, platforms: { ...platforms,
      'darwin-aarch64-app': platforms['linux-x86_64-appimage'] } }), /Unexpected artifact type/);
    assert.throws(() => check({ ...manifest, platforms: { ...platforms,
      'linux-x86_64-rpm': platforms['linux-x86_64-deb'] } }), /Unexpected artifact type/);
    const withoutArm = { ...platforms };
    delete withoutArm['darwin-aarch64'];
    assert.throws(() => check({ ...manifest, platforms: withoutArm }), /Missing updater platform: darwin-aarch64/);
    writeFileSync(join(dir, 'linux-x86_64.deb'), 'corrupt');
    assert.throws(() => check(manifest), /Invalid artifact signature/);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('re-signing an Authenticode-signed installer updates every manifest entry for that asset and nothing else', () => {
  const dir = mkdtempSync(join(tmpdir(), 'gitmini-updater-resign-'));
  try {
    const key = signer();
    const name = 'gitmini_0.1.0_x64-setup.exe';
    const url = (file) => 'https://github.com/test/gitmini/releases/download/v0.1.0/' + file;
    const unsigned = key.sign(Buffer.from('unsigned installer'));
    const entry = { url: url(name), signature: unsigned };
    const other = { url: url('gitmini_0.1.0_amd64.AppImage'), signature: 'untouched' };
    const manifest = { version: '0.1.0', platforms: {
      'windows-x86_64': { ...entry }, 'windows-x86_64-nsis': { ...entry }, 'linux-x86_64': { ...other },
    } };
    const signed = Buffer.from('installer after Authenticode signing');
    const signature = key.sign(signed);
    replaceSignature(manifest, name, signature + '\n');
    assert.equal(manifest.platforms['windows-x86_64'].signature, signature);
    assert.equal(manifest.platforms['windows-x86_64-nsis'].signature, signature);
    assert.equal(manifest.platforms['linux-x86_64'].signature, 'untouched');
    assert.throws(() => replaceSignature(manifest, 'other-setup.exe', signature), /No updater platform refers to other-setup\.exe/);
    // The updated manifest passes the same verification as a release built in one step.
    for (const [target, file, bytes] of [
      ['darwin-aarch64', 'a.app.tar.gz', 'a'], ['darwin-x86_64', 'b.app.tar.gz', 'b'], ['linux-x86_64', 'c.AppImage', 'c'],
    ]) {
      const sig = key.sign(Buffer.from(bytes));
      writeFileSync(join(dir, file), bytes);
      writeFileSync(join(dir, file + '.sig'), sig + '\n');
      manifest.platforms[target] = { url: url(file), signature: sig };
    }
    writeFileSync(join(dir, name), signed);
    writeFileSync(join(dir, name + '.sig'), signature + '\n');
    validateManifest(manifest, dir, expected(key.pubkey));
    // A stale signature (computed before Authenticode signing) is rejected.
    manifest.platforms['windows-x86_64'].signature = unsigned;
    assert.throws(() => validateManifest(manifest, dir, expected(key.pubkey)), /differs from the asset/);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('artifact names list each updater asset once and reject unsafe names', () => {
  const url = (file) => 'https://github.com/test/gitmini/releases/download/v0.1.0/' + file;
  const setup = { url: url('gitmini_0.1.0_x64-setup.exe'), signature: 's' };
  const manifest = { version: '0.1.0', platforms: {
    'windows-x86_64': setup, 'windows-x86_64-nsis': setup,
    'darwin-aarch64': { url: url('gitmini_aarch64.app.tar.gz'), signature: 's' },
  } };
  assert.deepEqual(artifactNames(manifest), ['gitmini_0.1.0_x64-setup.exe', 'gitmini_aarch64.app.tar.gz']);
  assert.throws(() => artifactNames({ platforms: {} }), /no updater artifact/);
  for (const name of ['..', '-rf', 'a%2Fb', 'a%20b']) {
    assert.throws(() => artifactNames({ platforms: { 'linux-x86_64': { url: url(name), signature: 's' } } }), /Invalid asset name/);
  }
});

test('re-signing replaces every throwaway build signature with the release key, and only that', () => {
  const dir = mkdtempSync(join(tmpdir(), 'gitmini-updater-resign-all-'));
  try {
    const throwaway = signer();
    const release = signer();
    const url = (file) => 'https://github.com/test/gitmini/releases/download/v0.1.0/' + file;
    const files = { 'darwin-aarch64': 'a.app.tar.gz', 'darwin-x86_64': 'b.app.tar.gz', 'windows-x86_64': 'c-setup.exe',
      'windows-x86_64-nsis': 'c-setup.exe', 'linux-x86_64': 'd.AppImage', 'linux-x86_64-deb': 'd.deb' };
    const manifest = { version: '0.1.0', platforms: {} };
    for (const [target, file] of Object.entries(files)) {
      const signature = throwaway.sign(Buffer.from(file));
      writeFileSync(join(dir, file), file);
      writeFileSync(join(dir, file + '.sig'), signature);
      manifest.platforms[target] = { url: url(file), signature };
    }
    const check = () => validateManifest(manifest, dir, expected(release.pubkey));
    // As built: the manifest is coherent but signed with a key the application does not trust.
    assert.throws(check, /different public key/);
    const names = artifactNames(manifest);
    assert.deepEqual(names, ['a.app.tar.gz', 'b.app.tar.gz', 'c-setup.exe', 'd.AppImage', 'd.deb']);
    // One artifact left with its build signature fails, naming nothing else.
    for (const file of names.slice(1)) writeFileSync(join(dir, file + '.sig'), release.sign(Buffer.from(file)) + '\n');
    assert.throws(() => resignAll(structuredClone(manifest), dir, '0.1.0', release.pubkey), /different public key/);
    writeFileSync(join(dir, 'a.app.tar.gz.sig'), release.sign(Buffer.from('a.app.tar.gz'), '0.0.9'));
    assert.throws(() => resignAll(structuredClone(manifest), dir, '0.1.0', release.pubkey), /must cover the built version: a\.app/);
    writeFileSync(join(dir, 'a.app.tar.gz.sig'), release.sign(Buffer.from('a.app.tar.gz')));
    writeFileSync(join(dir, 'e.rpm.sig'), throwaway.sign(Buffer.from('e.rpm')));
    assert.throws(() => resignAll(structuredClone(manifest), dir, '0.1.0', release.pubkey), /without a manifest entry: e\.rpm\.sig/);
    rmSync(join(dir, 'e.rpm.sig'));
    resignAll(manifest, dir, '0.1.0', release.pubkey);
    assert.equal(manifest.platforms['windows-x86_64'].signature, manifest.platforms['windows-x86_64-nsis'].signature);
    check();
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('the beta channel manifest only moves forward', () => {
  const manifest = (version) => ({ version });
  // a lower version is not written, whichever channel it comes from
  assert.equal(shouldWriteBeta(manifest('0.3.1'), manifest('0.4.0-beta.1')), false);
  assert.equal(shouldWriteBeta(manifest('0.4.0-beta.1'), manifest('0.4.0-beta.2')), false);
  // a newer beta is written, and so is the first one
  assert.equal(shouldWriteBeta(manifest('0.4.0-beta.2'), manifest('0.4.0-beta.1')), true);
  assert.equal(shouldWriteBeta(manifest('0.4.0-beta.1'), undefined), true);
  // a newer stable is written, and it beats its own betas
  assert.equal(shouldWriteBeta(manifest('0.4.0'), manifest('0.4.0-beta.2')), true);
  // an equal version is not written
  assert.equal(shouldWriteBeta(manifest('v0.4.0-beta.1'), manifest('0.4.0-beta.1')), false);
  assert.equal(compareVersions('1.0.0-alpha', '1.0.0-alpha.1'), -1);
  assert.equal(compareVersions('1.0.0-beta.2', '1.0.0-beta.11'), -1);
  assert.equal(compareVersions('1.0.0-1', '1.0.0-a'), -1);
  assert.throws(() => compareVersions('1.0', '1.0.0'), /Invalid version/);
});

test('the release version comes from the workspace and must match package.json and be semver', () => {
  const dir = mkdtempSync(join(tmpdir(), 'gitmini-updater-version-'));
  const write = (cargoVersion, npmVersion) => {
    writeFileSync(join(dir, 'Cargo.toml'),
      `[workspace]\nmembers = []\n\n[workspace.package]\nversion = "${cargoVersion}"\n\n[workspace.dependencies]\nversion = "9.9.9"\n`);
    writeFileSync(join(dir, 'package.json'), JSON.stringify({ name: 'gitmini', version: npmVersion }));
  };
  try {
    write('0.4.0', '0.4.0');
    assert.equal(releaseVersion(dir), '0.4.0');
    write('0.4.0-beta.1', '0.4.0-beta.1');
    assert.equal(releaseVersion(dir), '0.4.0-beta.1');
    write('0.4.0', '0.3.0');
    assert.throws(() => releaseVersion(dir), /versions must match/);
    write('0.4', '0.4');
    assert.throws(() => releaseVersion(dir), /semver workspace version/);
    writeFileSync(join(dir, 'Cargo.toml'), '[package]\nversion = "0.4.0"\n');
    assert.throws(() => releaseVersion(dir), /semver workspace version/);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
