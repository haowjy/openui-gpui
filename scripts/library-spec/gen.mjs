// Regenerates the vendored standard library from OpenUI's React package:
//   cd scripts/library-spec && npm install && node gen.mjs
// writes ../../assets/openui-library.json (the spec `openui_lang::Library` reads) and
// ../../assets/system-prompt.md (the system prompt models are given for that library).
// Bump the pinned @openuidev/react-ui version in package.json and in assets/README.md together.
import { openuiLibrary, openuiPromptOptions } from "@openuidev/react-ui/genui-lib";
import fs from "node:fs";

const out = new URL("../../assets/", import.meta.url);
fs.writeFileSync(new URL("openui-library.json", out), JSON.stringify(openuiLibrary.toSpec(), null, 2) + "\n");
fs.writeFileSync(new URL("system-prompt.md", out), openuiLibrary.prompt(openuiPromptOptions));
console.log("wrote assets/openui-library.json and assets/system-prompt.md");
