// Kiln for JavaScript: the Kiln FHIR validator compiled to WebAssembly, with the FHIR R4 core
// definitions and terminology bundled. Works in Node.js 18+ and in browsers/bundlers.
import init, { Kiln } from "./pkg/kiln_wasm.js";

const isNode = typeof process !== "undefined" && !!process.versions?.node;

async function asset(rel) {
  const url = new URL(rel, import.meta.url);
  if (isNode) {
    const { readFile } = await import("node:fs/promises");
    return new Uint8Array(await readFile(url));
  }
  const res = await fetch(url);
  if (!res.ok) throw new Error(`kiln-fhir: cannot load ${url} (${res.status})`);
  return new Uint8Array(await res.arrayBuffer());
}

let ready;
function boot() {
  ready ??= asset("./pkg/kiln_wasm_bg.wasm").then((bytes) => init({ module_or_path: bytes }));
  return ready;
}

const text = (r) => (typeof r === "string" ? r : JSON.stringify(r));

/**
 * Create a validator with FHIR R4 core loaded.
 * @param {object} [options]
 * @param {boolean} [options.terminology=true] load the bundled terminology and extension definitions
 * @param {Array<Uint8Array>} [options.packages] extra FHIR npm packages (.tgz bytes), e.g. an implementation guide
 * @param {Array<string|object>} [options.resources] extra conformance resources (StructureDefinition, ValueSet, ...)
 * @param {boolean} [options.bestPractice=false] report best-practice recommendations as warnings
 */
export async function createValidator(options = {}) {
  await boot();
  const k = new Kiln();
  const loaded = [k.loadPackage(await asset("./data/r4-core.tgz"))];
  if (options.terminology !== false) loaded.push(k.loadPackage(await asset("./data/r4-terminology.tgz")));
  for (const p of options.packages ?? []) loaded.push(k.loadPackage(p));
  (options.resources ?? []).forEach((r, i) => k.addResource(text(r), `resource-${i}.json`));
  if (options.bestPractice) k.setBestPractice(true);
  return {
    /** Packages loaded, as "name#version". */
    packages: loaded,
    /**
     * Validate a resource (an object, or JSON/XML text).
     * @returns {{valid: boolean, issues: Array<{severity: string, code: string, message: string, path: string, line: number, col: number, rule: string}>, outcome: object, ms: number}}
     */
    validate(resource, { profiles = [] } = {}) {
      return JSON.parse(k.validate(text(resource), JSON.stringify(profiles)));
    },
    /** Evaluate a FHIRPath expression against a resource. Returns the result collection. */
    fhirpath(expression, resource) {
      const r = JSON.parse(k.fhirpath(expression, resource == null ? "" : text(resource)));
      if (r.error) throw new Error(r.error);
      return r.result;
    },
    /** Convert between FHIR JSON and XML. `to` is "json" or "xml". */
    convert(resource, to) {
      const out = k.convert(text(resource), to === "xml" ? "xml" : "json");
      if (out.startsWith("Cannot convert:")) throw new Error(out);
      return out;
    },
    /** Canonical URLs of the profiles loaded from extra packages and resources. */
    profiles() {
      return JSON.parse(k.profiles());
    },
  };
}
