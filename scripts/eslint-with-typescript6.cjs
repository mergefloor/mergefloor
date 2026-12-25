// typescript-eslint does not support TypeScript 7 yet. Give ESLint the TypeScript 6 API.
// `tsc` and `pnpm typecheck` still use TypeScript 7.
const Module = require("node:module");
const path = require("node:path");

const resolve = Module._resolveFilename;
Module._resolveFilename = function (request, ...rest) {
  const target =
    request === "typescript" || request.startsWith("typescript/")
      ? request.replace("typescript", "@typescript/typescript6")
      : request;
  return resolve.call(this, target, ...rest);
};

require(path.join(path.dirname(require.resolve("eslint/package.json")), "bin/eslint.js"));
