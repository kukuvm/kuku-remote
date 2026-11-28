/**
 * Zero-dependency ISO/IEC 18004 QR Code Matrix Generator (Byte mode, ECC Level L, Versions 1–16).
 * Produces crisp, 100% offline SVG paths for Desktop QR Login without external npm packages.
 */

// Total data codewords & ECC codewords per block structure for ECC Level L, Versions 1..=16:
// [totalDataCodewords, ecCodewordsPerBlock, numBlocksGroup1, dataPerBlockG1, numBlocksGroup2, dataPerBlockG2]
const VERSION_L_SPECS: ReadonlyArray<readonly [number, number, number, number, number, number]> = [
  [0, 0, 0, 0, 0, 0], // placeholder v0
  [19, 7, 1, 19, 0, 0], // v1 (21x21)
  [34, 10, 1, 34, 0, 0], // v2 (25x25)
  [55, 15, 1, 55, 0, 0], // v3 (29x29)
  [80, 20, 1, 80, 0, 0], // v4 (33x33)
  [108, 26, 1, 108, 0, 0], // v5 (37x37)
  [136, 18, 2, 68, 0, 0], // v6 (41x41)
  [156, 20, 2, 78, 0, 0], // v7 (45x45)
  [194, 24, 2, 97, 0, 0], // v8 (49x49)
  [232, 30, 2, 116, 0, 0], // v9 (53x53)
  [274, 18, 2, 68, 2, 69], // v10 (57x57)
  [324, 20, 4, 81, 0, 0], // v11 (61x61)
  [370, 24, 2, 92, 2, 93], // v12 (65x65)
  [428, 26, 4, 107, 0, 0], // v13 (69x69)
  [461, 30, 3, 115, 1, 116], // v14 (73x73)
  [523, 22, 5, 87, 1, 88], // v15 (77x77)
  [589, 24, 5, 98, 1, 99], // v16 (81x81)
];

const ALIGNMENT_CENTERS: ReadonlyArray<readonly number[]> = [
  [],
  [],
  [6, 18],
  [6, 22],
  [6, 26],
  [6, 30],
  [6, 34],
  [6, 22, 38],
  [6, 24, 42],
  [6, 26, 46],
  [6, 28, 50],
  [6, 30, 54],
  [6, 32, 58],
  [6, 34, 62],
  [6, 26, 46, 66],
  [6, 26, 48, 70],
  [6, 26, 50, 74],
];

function gfMul(x: number, y: number): number {
  let z = 0;
  for (let i = 7; i >= 0; i--) {
    z = (z << 1) ^ ((z >>> 7) * 0x11d);
    z ^= ((y >>> i) & 1) * x;
  }
  return z;
}

function rsComputeDivisor(degree: number): Uint8Array {
  const result = new Uint8Array(degree);
  result[degree - 1] = 1;
  let root = 1;
  for (let i = 0; i < degree; i++) {
    for (let j = 0; j < degree; j++) {
      result[j] = gfMul(result[j], root);
      if (j + 1 < degree) result[j] ^= result[j + 1];
    }
    root = gfMul(root, 0x02);
  }
  return result;
}

function rsComputeRemainder(data: Uint8Array, divisor: Uint8Array): Uint8Array {
  const result = new Uint8Array(divisor.length);
  for (let i = 0; i < data.length; i++) {
    const factor = data[i] ^ result[0];
    result.copyWithin(0, 1);
    result[divisor.length - 1] = 0;
    for (let j = 0; j < divisor.length; j++) {
      result[j] ^= gfMul(divisor[j], factor);
    }
  }
  return result;
}

function appendBits(val: number, len: number, bits: number[]) {
  for (let i = len - 1; i >= 0; i--) {
    bits.push((val >>> i) & 1);
  }
}

export function encodeQrMatrix(text: string): boolean[][] {
  const utf8 = new TextEncoder().encode(text);
  let version = 1;
  while (version <= 16) {
    const capBytes = VERSION_L_SPECS[version][0];
    const countBits = version <= 9 ? 8 : 16;
    const neededBits = 4 + countBits + utf8.length * 8;
    if (neededBits <= capBytes * 8) break;
    version++;
  }
  if (version > 16) {
    throw new Error("QR payload exceeds Version 16 capacity");
  }

  const [totalDataCw, ecCwPerBlock, g1Blocks, g1DataCw, g2Blocks, g2DataCw] =
    VERSION_L_SPECS[version];
  const bits: number[] = [];
  appendBits(0b0100, 4, bits); // Byte mode
  appendBits(utf8.length, version <= 9 ? 8 : 16, bits);
  for (let i = 0; i < utf8.length; i++) {
    appendBits(utf8[i], 8, bits);
  }
  const dataBitCap = totalDataCw * 8;
  appendBits(0, Math.min(4, dataBitCap - bits.length), bits);
  appendBits(0, (8 - (bits.length % 8)) % 8, bits);
  let padToggle = 0;
  while (bits.length < dataBitCap) {
    appendBits(padToggle % 2 === 0 ? 0xec : 0x11, 8, bits);
    padToggle++;
  }

  const dataBytes = new Uint8Array(totalDataCw);
  for (let i = 0; i < bits.length; i++) {
    dataBytes[i >>> 3] |= bits[i] << (7 - (i & 7));
  }

  // Split into blocks & compute Reed-Solomon ECC
  const divisor = rsComputeDivisor(ecCwPerBlock);
  const blocksData: Uint8Array[] = [];
  const blocksEcc: Uint8Array[] = [];
  let offset = 0;
  for (let b = 0; b < g1Blocks + g2Blocks; b++) {
    const len = b < g1Blocks ? g1DataCw : g2DataCw;
    const slice = dataBytes.subarray(offset, offset + len);
    offset += len;
    blocksData.push(slice);
    blocksEcc.push(rsComputeRemainder(slice, divisor));
  }

  const interleaved: number[] = [];
  const maxDataLen = Math.max(g1DataCw, g2DataCw);
  for (let i = 0; i < maxDataLen; i++) {
    for (const blk of blocksData) {
      if (i < blk.length) interleaved.push(blk[i]);
    }
  }
  for (let i = 0; i < ecCwPerBlock; i++) {
    for (const ecc of blocksEcc) {
      interleaved.push(ecc[i]);
    }
  }

  const size = version * 4 + 17;
  const modules: boolean[][] = Array.from({ length: size }, () => Array(size).fill(false));
  const isFunc: boolean[][] = Array.from({ length: size }, () => Array(size).fill(false));

  const setFunc = (x: number, y: number, dark: boolean) => {
    modules[y][x] = dark;
    isFunc[y][x] = true;
  };

  // Timing patterns
  for (let i = 0; i < size; i++) {
    setFunc(6, i, i % 2 === 0);
    setFunc(i, 6, i % 2 === 0);
  }

  // Finder patterns + separators
  const drawFinder = (cx: number, cy: number) => {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const xx = cx + dx;
        const yy = cy + dy;
        if (xx >= 0 && xx < size && yy >= 0 && yy < size) {
          const dist = Math.max(Math.abs(dx), Math.abs(dy));
          setFunc(xx, yy, dist !== 2 && dist !== 4);
        }
      }
    }
  };
  drawFinder(3, 3);
  drawFinder(size - 4, 3);
  drawFinder(3, size - 4);

  // Alignment patterns
  const centers = ALIGNMENT_CENTERS[version];
  for (let i = 0; i < centers.length; i++) {
    for (let j = 0; j < centers.length; j++) {
      if (
        (i === 0 && j === 0) ||
        (i === 0 && j === centers.length - 1) ||
        (i === centers.length - 1 && j === 0)
      ) {
        continue;
      }
      const cx = centers[j];
      const cy = centers[i];
      for (let dy = -2; dy <= 2; dy++) {
        for (let dx = -2; dx <= 2; dx++) {
          setFunc(cx + dx, cy + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
        }
      }
    }
  }

  // Reserve format info & dark module
  for (let i = 0; i <= 8; i++) {
    if (i !== 6) {
      setFunc(8, i, false);
      setFunc(i, 8, false);
    }
  }
  for (let i = 0; i < 8; i++) {
    setFunc(size - 1 - i, 8, false);
    setFunc(8, size - 1 - i, false);
  }
  setFunc(8, size - 8, true);

  // Version info for v >= 7
  if (version >= 7) {
    let rem = version;
    for (let i = 0; i < 12; i++) rem = (rem << 1) ^ ((rem >>> 11) * 0x1f25);
    const vBits = (version << 12) | rem;
    for (let i = 0; i < 18; i++) {
      const bit = ((vBits >>> i) & 1) !== 0;
      const a = size - 11 + (i % 3);
      const b = Math.floor(i / 3);
      setFunc(a, b, bit);
      setFunc(b, a, bit);
    }
  }

  // Zigzag codewords placement
  let bitIdx = 0;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let vert = 0; vert < size; vert++) {
      for (let j = 0; j < 2; j++) {
        const x = right - j;
        const upward = ((right + 1) & 2) === 0;
        const y = upward ? size - 1 - vert : vert;
        if (!isFunc[y][x] && bitIdx < interleaved.length * 8) {
          const dark = ((interleaved[bitIdx >>> 3] >>> (7 - (bitIdx & 7))) & 1) !== 0;
          modules[y][x] = dark;
          bitIdx++;
        }
      }
    }
  }

  // Apply Mask 0 `(x + y) % 2 === 0` & write Format Bits for ECC L (`01`) + Mask `000`
  const mask = 0;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      if (!isFunc[y][x] && (x + y) % 2 === 0) {
        modules[y][x] = !modules[y][x];
      }
    }
  }

  const fmtData = (0b01 << 3) | mask;
  let fmtRem = fmtData;
  for (let i = 0; i < 10; i++) fmtRem = (fmtRem << 1) ^ ((fmtRem >>> 9) * 0x537);
  const fmtBits = ((fmtData << 10) | fmtRem) ^ 0x5412;

  for (let i = 0; i <= 5; i++) setFunc(8, i, ((fmtBits >>> i) & 1) !== 0);
  setFunc(8, 7, ((fmtBits >>> 6) & 1) !== 0);
  setFunc(8, 8, ((fmtBits >>> 7) & 1) !== 0);
  setFunc(7, 8, ((fmtBits >>> 8) & 1) !== 0);
  for (let i = 9; i < 15; i++) setFunc(14 - i, 8, ((fmtBits >>> i) & 1) !== 0);

  for (let i = 0; i < 8; i++) setFunc(size - 1 - i, 8, ((fmtBits >>> i) & 1) !== 0);
  for (let i = 8; i < 15; i++) setFunc(8, size - 15 + i, ((fmtBits >>> i) & 1) !== 0);
  setFunc(8, size - 8, true);

  return modules;
}

export function buildQrSvgPath(matrix: boolean[][]): { viewBoxSize: number; pathData: string } {
  const n = matrix.length;
  const quiet = 3;
  const parts: string[] = [];
  for (let y = 0; y < n; y++) {
    for (let x = 0; x < n; x++) {
      if (matrix[y][x]) {
        parts.push(`M${x + quiet},${y + quiet}h1v1h-1z`);
      }
    }
  }
  return {
    viewBoxSize: n + quiet * 2,
    pathData: parts.join(""),
  };
}
