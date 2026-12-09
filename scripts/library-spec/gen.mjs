// Regenerates the vendored standard library from OpenUI's React package:
//   cd scripts/library-spec && npm install && node gen.mjs
// writes, in ../../assets/:
// - openui-library.json: the spec `openui_gpui_lang::Library` reads;
// - system-prompt.md: the system prompt models are given for that library;
// - gateway-system-prompt.txt: the same library as OpenUI Gateway's managed config block
//   (`generateSystemPrompt({ cloud: true, library })`); the Gateway assembles the prompt
//   itself and validates the reply against the library while it streams.
// Bump the pinned @openuidev/react-ui version in package.json and in assets/README.md together.
import { openuiLibrary, openuiPromptOptions } from "@openuidev/react-ui/genui-lib";
import { generateSystemPrompt } from "@openuidev/lang-core";
import fs from "node:fs";

const out = new URL("../../assets/", import.meta.url);
const spec = openuiLibrary.toSpec();
fs.writeFileSync(new URL("openui-library.json", out), JSON.stringify(spec, null, 2) + "\n");
fs.writeFileSync(new URL("system-prompt.md", out), openuiLibrary.prompt(openuiPromptOptions));
fs.writeFileSync(
  new URL("gateway-system-prompt.txt", out),
  generateSystemPrompt({ cloud: true, library: spec, promptOptions: openuiPromptOptions }),
);
console.log("wrote assets/openui-library.json, system-prompt.md and gateway-system-prompt.txt");
