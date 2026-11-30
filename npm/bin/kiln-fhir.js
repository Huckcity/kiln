#!/usr/bin/env node
// kiln-fhir: validate FHIR R4 resources from the command line (WebAssembly build).
// For CI-scale runs, IG autoloading and a terminology server, use the native kiln binary.
import { readFile, readdir, stat } from "node:fs/promises";
import { join } from "node:path";
import { createValidator } from "../index.js";

const args = process.argv.slice(2);
if (!args.length || args.includes("-h") || args.includes("--help")) {
  console.log(`kiln-fhir: validate FHIR R4 resources (JSON or XML)

usage: kiln-fhir [--ig package.tgz]... [--profile url]... [--json] <file|dir>...

  --ig <file.tgz>     load an implementation guide package (repeatable)
  --profile <url>     also validate against this profile (repeatable)
  --json              print results as JSON
  --best-practice     report best-practice recommendations as warnings

Exit status: 0 = no errors, 1 = validation errors, 2 = usage problem.
Native binaries, the $validate server and Kiln Pro: https://kilnfhir.com/`);
  process.exit(args.length ? 0 : 2);
}

const igs = [], profiles = [], inputs = [];
let json = false, bestPractice = false;
for (let i = 0; i < args.length; i++) {
  const a = args[i];
  if (a === "--ig") igs.push(args[++i]);
  else if (a === "--profile") profiles.push(args[++i]);
  else if (a === "--json") json = true;
  else if (a === "--best-practice") bestPractice = true;
  else if (a.startsWith("-")) { console.error(`unknown option ${a}`); process.exit(2); }
  else inputs.push(a);
}

async function expand(p) {
  if ((await stat(p)).isDirectory()) {
    const out = [];
    for (const e of await readdir(p)) out.push(...(await expand(join(p, e))));
    return out;
  }
  return /\.(json|xml)$/i.test(p) ? [p] : [];
}

const packages = await Promise.all(igs.map(async (f) => new Uint8Array(await readFile(f))));
const v = await createValidator({ packages, bestPractice });
const files = (await Promise.all(inputs.map(expand))).flat();
let errors = 0;
const results = [];
for (const f of files) {
  const r = v.validate(await readFile(f, "utf8"), { profiles });
  const n = r.issues.filter((i) => i.severity === "error" || i.severity === "fatal").length;
  errors += n;
  if (json) { results.push({ file: f, ...r }); continue; }
  console.log(`${n ? "✗" : "✓"} ${f}`);
  for (const i of r.issues) console.log(`  ${i.severity.padEnd(11)} ${i.line}:${i.col}  ${i.path}  ${i.message}`);
}
if (json) console.log(JSON.stringify(results, null, 2));
else console.log(`\n${files.length} file(s), ${errors} error(s)`);
process.exit(errors ? 1 : 0);
