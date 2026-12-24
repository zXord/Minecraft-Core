#!/usr/bin/env node
const fs = require('node:fs/promises');
const sharp = require('sharp');

const sizes = [256, 128, 96, 64, 48, 40, 32, 24, 20, 16];

async function render(source, size) {
  const png = await sharp(source).resize(size, size).png({ compressionLevel: 9 }).toBuffer();
  if (png.length <= 65535) return png;
  // Quantize only oversized frames. Keep the original artwork lossless.
  return sharp(source).resize(size, size)
    .png({ palette: true, colours: 256, effort: 10, dither: 0.65 }).toBuffer();
}

async function windowsIcon(pngs) {
  const { default: pngToIco } = await import('png-to-ico');
  const bitmap = await pngToIco(pngs);
  const directory = Buffer.from(bitmap.subarray(0, 6 + sizes.length * 16));
  const frames = [];
  let offset = directory.length;
  for (const [i, size] of sizes.entries()) {
    const entry = 6 + i * 16;
    const length = bitmap.readUInt32LE(entry + 8);
    const start = bitmap.readUInt32LE(entry + 12);
    // Keep native bitmaps at small sizes. The Windows resource editor
    // truncates frame lengths above 65535, so use PNGs for larger frames.
    const frame = size >= 96 ? pngs[i] : bitmap.subarray(start, start + length);
    // Include the explicit 32-bit color plane size in each BITMAPINFOHEADER.
    if (size < 96) frame.writeUInt32LE(size * size * 4, 20);
    if (frame.length > 65535) throw new Error(size + 'px icon exceeds the resource editor limit');
    directory.writeUInt32LE(frame.length, entry + 8);
    directory.writeUInt32LE(offset, entry + 12);
    offset += frame.length;
    frames.push(frame);
  }
  return Buffer.concat([directory, ...frames]);
}

async function generate() {
  const source = await fs.readFile('icon.png');
  const { width, height, hasAlpha } = await sharp(source).metadata();
  if (width !== height || width < 256 || !hasAlpha) {
    throw new Error('Use a square icon.png with transparency, at least 256 pixels wide.');
  }
  const pngs = await Promise.all(sizes.map(size => render(source, size)));
  const ico = await windowsIcon(pngs);
  await fs.mkdir('build-resources/icons', { recursive: true });
  await fs.mkdir('public', { recursive: true });
  await fs.writeFile('build-resources/icon.ico', ico);
  await fs.writeFile('build-resources/icons/tray.png', pngs[sizes.indexOf(16)]);
  // Use a 3x raster for the 32-unit header on high-DPI screens.
  await fs.writeFile('build-resources/icons/compact.png', pngs[sizes.indexOf(96)]);
  await fs.writeFile('public/icon.png', source);
  console.log('Generated launcher artwork and ' + sizes.length + ' Windows icon sizes.');
}

generate().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
