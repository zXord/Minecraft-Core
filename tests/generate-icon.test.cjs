const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const { execFile } = require('node:child_process');
const { promisify } = require('node:util');
const test = require('node:test');
const sharp = require('sharp');

const exec = promisify(execFile);
const repository = path.resolve(__dirname, '..');

async function generatedFixture(t) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'minecraft-generated-icon-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  await fs.copyFile(path.join(repository, 'icon.png'), path.join(root, 'icon.png'));
  await exec(process.execPath, [path.join(repository, 'scripts/generate-icon.cjs')], { cwd: root, windowsHide: true });
  return { root, iconPath: path.join(root, 'build-resources/icon.ico') };
}

function frames(bytes) {
  assert.equal(bytes.readUInt16LE(0), 0);
  assert.equal(bytes.readUInt16LE(2), 1);
  return Array.from({ length: bytes.readUInt16LE(4) }, (_, index) => {
    const entry = 6 + index * 16;
    const size = bytes.readUInt32LE(entry + 8);
    const offset = bytes.readUInt32LE(entry + 12);
    return { width: bytes[entry] || 256, height: bytes[entry + 1] || 256, size, offset, image: bytes.subarray(offset, offset + size) };
  });
}

test('generated application icon preserves all sizes without overflowing the resource editor frame length', async t => {
  // The bundled resource editor truncates frame lengths above UINT16_MAX.
  // Uncompressed 256px/128px BMPs recreate the malformed executable groups.
  const fixture = await generatedFixture(t);
  const bytes = await fs.readFile(fixture.iconPath);
  const images = frames(bytes);
  assert.deepEqual(images.map(image => image.width), [256, 128, 96, 64, 48, 40, 32, 24, 20, 16]);
  let expectedOffset = 6 + images.length * 16;
  for (const frame of images) {
    assert.equal(frame.width, frame.height);
    assert.equal(frame.offset, expectedOffset);
    assert.equal(frame.image.length, frame.size);
    assert.ok(frame.size <= 65535, `${frame.width}px icon exceeds the editor's length field: ${frame.size}`);
    expectedOffset += frame.size;
    if (frame.width >= 96) {
      const metadata = await sharp(frame.image).metadata();
      assert.equal(metadata.format, 'png');
      assert.equal(metadata.width, frame.width);
      assert.equal(metadata.height, frame.height);
    } else {
      assert.equal(frame.image.readUInt32LE(0), 40, 'small frames retain the existing Windows bitmap representation');
    }
  }
  assert.equal(expectedOffset, bytes.length);
});

test('the launcher, web panel and Windows icons all use the Loot Chest artwork', async t => {
  const fixture = await generatedFixture(t);
  const source = await fs.readFile(path.join(repository, 'icon.png'));
  const artwork = size => sharp(source).resize(size, size).ensureAlpha().raw().toBuffer();
  for (const name of ['icon.png', 'public/icon.png']) {
    assert.ok((await fs.readFile(path.join(fixture.root, name))).equals(source), name);
  }
  // The header can be over 80 physical pixels on a high-DPI screen.
  for (const [name, size] of [['compact', 96], ['tray', 16]]) {
    const file = sharp(path.join(fixture.root, 'build-resources/icons', name + '.png'));
    const img = await file.metadata();
    assert.deepEqual([img.width, img.height, img.hasAlpha], [size, size, true]);
    assert.ok((await file.raw().toBuffer()).equals(await artwork(size)), name);
  }
  for (const { image, width: n } of frames(await fs.readFile(fixture.iconPath))) {
    const expected = await artwork(n);
    if (n >= 96) {
      const actual = await sharp(image).ensureAlpha().raw().toBuffer();
      if (n === 256) {
        // The largest frame uses a palette to fit the 16-bit Windows resource length.
        // RGB underneath a transparent pixel is arbitrary. Compare visible color and coverage.
        let colorError = 0;
        let alphaError = 0;
        for (let i = 0; i < expected.length; i += 4) {
          const alpha = actual[i + 3];
          const original = expected[i + 3];
          alphaError += Math.abs(alpha - original);
          for (let c = i; c < i + 3; c++) {
            colorError += Math.abs(actual[c] * alpha - expected[c] * original) / 255;
          }
        }
        assert.ok(colorError / (n * n * 3) < 4, 'the palette preserves visible colors');
        assert.ok(alphaError / (n * n) < 1, 'the palette preserves the silhouette');
      } else {
        assert.ok(actual.equals(expected), n + 'px PNG');
      }
    } else {
      // The color part of a Windows icon bitmap is upside-down BGRA.
      const pixels = Buffer.alloc(n * n * 4);
      for (let y = 0; y < n; y++) {
        for (let x = 0; x < n; x++) {
          const i = 40 + ((n - 1 - y) * n + x) * 4;
          pixels.set([image[i + 2], image[i + 1], image[i], image[i + 3]], (y * n + x) * 4);
        }
      }
      assert.ok(pixels.equals(expected), n + 'px bitmap');
    }
  }
  for (const name of ['build-resources/icon.ico', 'build-resources/icons/compact.png',
    'build-resources/icons/tray.png', 'public/icon.png']) {
    const generated = await fs.readFile(path.join(fixture.root, name));
    assert.ok(generated.equals(await fs.readFile(path.join(repository, name))), name + ' needs npm run build:icons');
  }
});

test('resource editing preserves every generated frame length and bytes in the executable', {
  skip: process.platform !== 'win32', timeout: 30000
}, async t => {
  const fixture = await generatedFixture(t);
  const exePath = path.join(fixture.root, 'icon-fixture.exe');
  // A clean release checkout has no Electron download. Edit a disposable copy of the
  // pinned Windows archive tool and leave the original untouched.
  await fs.copyFile(path.join(repository, 'vendor/7zip/x64/7z.exe'), exePath);
  await require('rcedit')(exePath, { icon: fixture.iconPath });
  const pe = require('pe-library');
  const resource = pe.NtExecutableResource.from(pe.NtExecutable.from(await fs.readFile(exePath), { ignoreCert: true }));
  const groups = resource.entries.filter(entry => entry.type === 14);
  assert.equal(groups.length, 1);
  const group = Buffer.from(groups[0].bin);
  const expected = frames(await fs.readFile(fixture.iconPath));
  assert.equal(group.readUInt16LE(4), expected.length);
  for (let index = 0; index < expected.length; index++) {
    const offset = 6 + index * 14;
    const id = group.readUInt16LE(offset + 12);
    const entry = resource.entries.find(item => item.type === 3 && item.id === id && item.lang === groups[0].lang);
    assert.ok(entry);
    assert.equal(group.readUInt32LE(offset + 8), entry.bin.byteLength, `frame ${index} declared length must be exact`);
    assert.deepEqual(Buffer.from(entry.bin), expected[index].image);
  }
  await require('../scripts/afterPack.cjs').verifyWindowsExecutableIcon({ exePath, iconPath: fixture.iconPath });
});
