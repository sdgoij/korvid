// Project adapter for `@napi-rs/image`. The package's generated loader picks a
// platform package with dynamic `require()` paths and Node-only runtime probes,
// which Korvid's static module graph cannot follow. This adapter selects the
// admitted platform package's native binding through the Node-API bridge and
// exposes the small `Transformer` surface this example uses.

import { loadPackageAddon } from "korvid/napi-loader";

export const ResizeFit = { Cover: 0, Fill: 1, Inside: 2 };
export const ResizeFilterType = {
  Nearest: 0,
  Triangle: 1,
  CatmullRom: 2,
  Gaussian: 3,
  Lanczos3: 4,
};
export const FastResizeFilter = {
  Box: 0,
  Bilinear: 1,
  Hamming: 2,
  CatmullRom: 3,
  Mitchell: 4,
  Lanczos3: 5,
};

function candidatePackages() {
  const platform = process.platform;
  const arch = process.arch;
  if (platform === "win32") {
    if (arch === "x64") return ["@napi-rs/image-win32-x64-msvc"];
    if (arch === "arm64") return ["@napi-rs/image-win32-arm64-msvc"];
    if (arch === "ia32") return ["@napi-rs/image-win32-ia32-msvc"];
  } else if (platform === "darwin") {
    if (arch === "x64") return ["@napi-rs/image-darwin-x64"];
    if (arch === "arm64") return ["@napi-rs/image-darwin-arm64"];
  } else if (platform === "linux") {
    if (arch === "x64") {
      return ["@napi-rs/image-linux-x64-gnu", "@napi-rs/image-linux-x64-musl"];
    }
    if (arch === "arm64") {
      return ["@napi-rs/image-linux-arm64-gnu", "@napi-rs/image-linux-arm64-musl"];
    }
    if (arch === "arm") return ["@napi-rs/image-linux-arm-gnueabihf"];
  }
  throw new Error("@napi-rs/image has no prebuilt binding for " + platform + "-" + arch);
}

let cachedBinding = null;

function binding() {
  if (cachedBinding !== null) {
    return cachedBinding;
  }
  const errors = [];
  const candidates = candidatePackages();
  for (let index = 0; index < candidates.length; index++) {
    const name = candidates[index];
    try {
      cachedBinding = loadPackageAddon(name);
      return cachedBinding;
    } catch (error) {
      errors.push(name + ": " + (error && error.message ? error.message : String(error)));
    }
  }
  throw new Error("@napi-rs/image could not load a native binding (" + errors.join("; ") + ")");
}

export function Transformer(input) {
  if (!(this instanceof Transformer)) {
    return new Transformer(input);
  }
  const native = binding();
  const NativeTransformer = native.Transformer;
  this._inner = new NativeTransformer(input);
}

Transformer._wrap = function (inner) {
  const instance = Object.create(Transformer.prototype);
  instance._inner = inner;
  return instance;
};

Transformer.once = function (input) {
  return new Transformer(input);
};

Transformer.fromSvg = function (input, backgroundOrOptions = undefined) {
  const NativeTransformer = binding().Transformer;
  return Transformer._wrap(NativeTransformer.fromSvg(input, backgroundOrOptions));
};

Transformer.fromRgbaPixels = function (input, width, height) {
  const NativeTransformer = binding().Transformer;
  return Transformer._wrap(NativeTransformer.fromRgbaPixels(input, width, height));
};

Transformer.prototype.metadata = function (withExif = undefined, signal = undefined) {
  return this._inner.metadata(withExif, signal);
};

Transformer.prototype.metadataSync = function (withExif = undefined) {
  return this._inner.metadataSync(withExif);
};

Transformer.prototype.resize = function (widthOrOptions, height = undefined, filter = undefined, fit = undefined) {
  if (arguments.length <= 1) {
    this._inner.resize(widthOrOptions);
  } else if (arguments.length === 2) {
    this._inner.resize(widthOrOptions, height);
  } else if (arguments.length === 3) {
    this._inner.resize(widthOrOptions, height, filter);
  } else {
    this._inner.resize(widthOrOptions, height, filter, fit);
  }
  return this;
};

Transformer.prototype.fastResize = function (options) {
  this._inner.fastResize(options);
  return this;
};

Transformer.prototype.grayscale = function () {
  this._inner.grayscale();
  return this;
};

Transformer.prototype.rotate = function (orientation = undefined) {
  this._inner.rotate(orientation);
  return this;
};

Transformer.prototype.crop = function (x, y, width, height) {
  this._inner.crop(x, y, width, height);
  return this;
};

Transformer.prototype.webp = function (quality = undefined, signal = undefined) {
  return this._inner.webp(quality, signal);
};

Transformer.prototype.webpSync = function (quality = undefined) {
  return this._inner.webpSync(quality);
};

Transformer.prototype.png = function (options = undefined, signal = undefined) {
  return this._inner.png(options, signal);
};

Transformer.prototype.pngSync = function (options = undefined) {
  return this._inner.pngSync(options);
};

Transformer.prototype.jpeg = function (quality = undefined, signal = undefined) {
  return this._inner.jpeg(quality, signal);
};

Transformer.prototype.jpegSync = function (quality = undefined) {
  return this._inner.jpegSync(quality);
};

Transformer.prototype.rawPixels = function (signal = undefined) {
  return this._inner.rawPixels(signal);
};

Transformer.prototype.rawPixelsSync = function () {
  return this._inner.rawPixelsSync();
};
