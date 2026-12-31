// The built-in "builtin:bufferutil" adapter for the `bufferutil` package:
// the binary mask/unmask helpers implemented in plain JS over typed arrays.
export function mask(source, mask, output, offset, length) {
  for (let index = 0; index < length; index++) {
    output[offset + index] = source[index] ^ mask[index & 3];
  }
}

export function unmask(buffer, mask) {
  for (let index = 0; index < buffer.length; index++) {
    buffer[index] ^= mask[index & 3];
  }
}

export default {
  mask,
  unmask,
};
