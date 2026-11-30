# Kiln

**A fast, standalone FHIR validator.** Kiln checks FHIR R4 and R5 resources against the specification, implementation guide profiles and terminology. It's a single binary with no JVM; it starts in about 30 ms and validates a typical resource in a few milliseconds. The same engine runs in the browser as WebAssembly.

- **Try it in the browser:** https://kilnfhir.com/ (nothing to install; validation runs locally in the page)
- **Download:** [releases](https://github.com/Huckcity/kiln/releases) for Linux (x86-64, ARM64, static), macOS (Apple silicon, Intel) and Windows

```console
$ kiln validate observation.json
observation.json:1:1 ERROR       Observation — Observation.code: minimum required = 1, but only found 0 (from http://hl7.org/fhir/StructureDefinition/Observation|4.0.1)
observation.json:4:13 ERROR       Observation.status — The value provided ('complete') was not found in the value set 'ObservationStatus' (http://hl7.org/fhir/ValueSet/observation-status|4.0.1), and a code is required from this value set  (error message = Unknown code 'complete')
observation.json:9:24 ERROR       Observation.effective.ofType(dateTime) — Not a valid date/time ('2026-02-30T09:15:00Z')
observation.json:10:106 ERROR       Observation.value.ofType(Quantity).code — Error processing unit 'beats/min': 'beats/min' is not a valid UCUM unit
observation.json:13:3 ERROR       Observation — Unrecognized property 'colour'
1 file(s): 6 error(s), 0 warning(s), 0 information — 1 with errors (26 ms loading, 33 ms total)
```

(One line is omitted: like the reference validator, Kiln also reports that it couldn't work out which code system `complete` belongs to.)

## Why

Every system that exchanges FHIR has to check what it sends and receives against the base specification and against the profiles it has agreed to: US Core, IPS, national base profiles, payer and lab guides. Today the only complete open-source option is HL7's Java validator. It's the reference, but it takes seconds to start and gigabytes of memory, and it can't run in a browser, an edge function or a small container. The Firely .NET validator is commercial. Kiln is an independent implementation in Rust, written from the FHIR specification and **scored against HL7's own validator test suite**.

## How Kiln is judged

Every number below comes from a full run of the released binary against corpora Kiln didn't write. The harness is in [`crates/kiln-cli/examples/manifest.rs`](crates/kiln-cli/examples/manifest.rs), and the per-suite tables are in [`docs/results/`](docs/results/).

### HL7's validator test suite

[`fhir-test-cases`](https://github.com/FHIR/fhir-test-cases) is the test suite HL7 maintains for its reference Java validator. Each test is a resource plus its setup (packages, supporting definitions, profiles) and the OperationOutcome the Java validator produces. Kiln runs every R4 and R5 test whose input is FHIR JSON or XML and compares its errors with the reference:

- **same verdict:** both say valid, or both say invalid
- **same error count:** exactly as many errors as the reference
- **same error locations:** the same multiset of error paths (`Patient.name[0].given[1]`)

| Run | Steps | Same verdict | Same error count | Same error locations |
|---|---|---|---|---|
| FHIR R4, offline | 898 | **83.1%** | 74.7% | 72.7% |
| FHIR R4, with tx.fhir.org for SNOMED CT, LOINC etc. | 898 | **84.9%** | 75.1% | 73.1% |
| FHIR R5, offline | 478 | 76.2% | 65.5% | 59.8% |

The same suite publishes outcomes from two other validators, so Kiln can be compared with them under the same judge (HL7's expected outcome) on the steps where they took part:

| Steps with an outcome from… | Validator | Same verdict | Same error count | Same error locations |
|---|---|---|---|---|
| Firely SDK (167 R4 steps) | **Kiln** (offline) | **85.6%** | **76.6%** | **74.9%** |
| | Firely SDK (current) | 69.5% | 56.3% | 50.3%* |
| Brian Postlethwaite's .NET validator (71 R4 steps, mostly Questionnaires) | **Kiln** (offline) | **95.8%** | **91.5%** | **88.7%** |
| | .NET validator | 91.5% | 81.7% | 33.8%* |

\* These validators write paths in their own formats, so the location column understates them. Verdict and count are directly comparable.

### Against the reference validator itself

HL7's validator (7.0.8, Java 25) and Kiln both validated all 2,912 official R4 example resources on the same machine (Ryzen 7 5800X, 16 threads, warm package caches, no terminology server):

| | Kiln | HL7 Java validator |
|---|---|---|
| All 2,912 examples | **4.2 s**, 1.3 GB peak | 435 s, 6.2 GB peak |
| One resource, start to finish | **0.02–0.07 s**, 37 MB | 8.9 s, 1.4 GB |
| Same valid/invalid verdict as the reference, per file | **93.7%** | (reference) |
| Same error count as the reference, per file | 86.5% | (reference) |

Most remaining disagreement comes from configuration rather than rules: run without a terminology server, the Java validator reports codes from systems it can't load (currencies, some HL7 code systems) as errors, where Kiln reports that it can't check them. In a handful of files Kiln is stricter: it rejects invalid UCUM codes in the spec's own examples (`drop`, `mEq`, `ea`, `mcg`), which the reference doesn't check offline.

### FHIRPath

Kiln has its own FHIRPath engine, used for invariants, slicing discriminators, search parameters and the `fhirpath` command. Against HL7's official FHIRPath test suites:

| Suite | Passed |
|---|---|
| `tests-fhir-r4.xml` | **1,060 of 1,110 (95.5%)** |
| `tests-fhir-r5.xml` | **1,199 of 1,269 (94.5%)** |

Tests in the suites' "custom" mode (C-CDA document functions) aren't counted.

### The input layer

Every one of the **1,135 official R4 XML examples** parses with no issues, and converts to JSON that is identical to HL7's published JSON for the same example. The comparison ignores `meta`, where the two publications differ, and narrative whitespace.

### Speed and memory

On an AMD Ryzen 7 5800X (16 threads), with the R4 core, terminology, extensions and tools packages loaded:

| Task | Time | Peak memory |
|---|---|---|
| Validate one resource, start to finish | 20–70 ms | 37 MB |
| Validate all 2,912 official R4 examples (200 MB) | 4.2 s | 1.3 GB |

Package loading is lazy: definitions are indexed from each package's `.index.json` and parsed on first use, so startup doesn't grow with the size of the IGs you load.

## Install

Download a [release archive](https://github.com/Huckcity/kiln/releases) (Linux x86-64 and arm64, macOS Apple silicon and Intel, Windows), unpack it and put `kiln` on your `PATH`. Or build from source with Rust 1.87 or later:

```sh
cargo install --git https://github.com/Huckcity/kiln kiln-fhir-cli
```

As a container (Linux amd64 and arm64), serving `$validate` on port 8080 with a volume for the package cache:

```sh
docker run -p 8080:8080 -v fhir-packages:/packages ghcr.io/huckcity/kiln:latest
docker run --rm -v "$PWD:/work" ghcr.io/huckcity/kiln validate /work/patient.json
```

For JavaScript there is a WebAssembly build with R4 core and terminology bundled, for Node.js 18+ and the browser: see [`npm/`](npm/README.md) (`createValidator()`, `validate()`, `fhirpath()`, `convert()`).

Kiln uses the standard FHIR package cache (`~/.fhir/packages`) shared with other FHIR tools. Missing packages are downloaded from packages.fhir.org on first use.

## Use

### Command line

```sh
kiln validate patient.json                         # one file
kiln validate examples/                            # every .json/.xml in a folder, in parallel
kiln validate bundle.json --ig hl7.fhir.us.core#7.0.0
kiln validate obs.json --profile http://hl7.org/fhir/StructureDefinition/vitalsigns
kiln validate obs.json --load my-profiles/         # definitions from local files
kiln validate obs.json --output outcome            # an OperationOutcome as JSON
kiln validate --fhir 5.0 resource.json             # R5
kiln fhirpath "Patient.name.where(use = 'official').given" patient.json
kiln convert patient.xml patient.json              # FHIR XML <-> JSON
```

The exit status is 0 when there are no errors, 1 when there are, and 2 for usage or setup problems, so it slots straight into CI.

Terminology that isn't in the loaded packages (SNOMED CT, LOINC, RxNorm, ICD and so on) is checked through a FHIR terminology server: tx.fhir.org by default, `--tx <url>` for another, or `--no-tx` to stay offline. Responses are cached on disk. `--auto-ig` downloads the implementation guides that declared profiles and extensions come from, using the FHIR IG registry.

### Server

```sh
kiln serve --port 8080 --ig hl7.fhir.us.core#7.0.0
curl -X POST --data-binary @patient.json -H 'Content-Type: application/fhir+json' 'http://localhost:8080/$validate'
```

`POST /$validate` (or `/{type}/$validate`) takes a resource, or a `Parameters` with `resource` and `profile`, and returns an OperationOutcome. `GET /metadata` and `GET /health` are there for orchestration.

### GitHub Actions

```yaml
- uses: Huckcity/kiln@v0.1.0
  with:
    files: fhir/
    ig: hl7.fhir.us.core#7.0.0
```

### In the browser

The [web app](https://kilnfhir.com/) validates, evaluates FHIRPath and converts formats with the R4 definitions loaded. You can add your own StructureDefinitions or IG packages (`.tgz`). `crates/kiln-wasm` is the WebAssembly binding it uses: `new Kiln()`, `loadPackage(bytes)`, `validate(text, profilesJson)`, `fhirpath(expr, text)`, `convert(text, "xml")`.

### As a library

```rust
use kiln::{validator::Validator, Context};
use std::sync::Arc;

let mut ctx = Context::new();
// an npm package: the .tgz from packages.fhir.org, or an extracted folder
ctx.load_package_path("hl7.fhir.r4.core-4.0.1.tgz".as_ref())?;
let validator = Validator::new(Arc::new(ctx));
let outcome = validator.validate_text(&std::fs::read_to_string("patient.json")?);
println!("{}", outcome.to_json().to_string_pretty());          // an OperationOutcome
```

## What it checks

- **Parsing:** JSON (with recovery from comments, missing or trailing commas and unquoted names, each reported) and XML (namespaces, element order, attributes, text). Primitive JSON types, arrays versus single values, `_element` siblings, XHTML.
- **Structure:** cardinality, unknown elements, choice types and the types allowed by profiles, content references, contained resources and resources in Bundles.
- **Data types:** every primitive's lexical form and range, calendar-valid dates, time zones on times, base64, UCUM units, Attachments (stated size against actual), Identifier and Coding rules.
- **Profiles:** snapshots generated from differentials, fixed and pattern values, `minValue` and `maxValue` (including quantities after UCUM conversion), `maxLength`, `mustHaveValue`, type profiles and `profile-element`, and profiles applied to Bundle entries.
- **Slicing:** value, pattern, exists, type and profile discriminators, including `resolve()`, `extension('…')` and `ofType()` paths, re-slicing, ordered and closed slicing, and slice cardinality.
- **Extensions:** resolution, the context rules (element, extension and FHIRPath contexts, plus context invariants), modifier extensions, versioned URLs and undefined sub-extensions.
- **Invariants:** every FHIRPath constraint in the definitions, with errata for the known-wrong R4 expressions.
- **Terminology:** local ValueSet expansion (filters, nested value sets, excludes, pre-expansions), CodeSystem lookup with hierarchy and displays, required, extensible and preferred bindings, and terminology-server checks for everything else.
- **References and Bundles:** reference format, target types and target profiles, aggregation, `fullUrl` rules, resolution inside Bundles and contained resources, document and message reachability, unreferenced contained resources.
- **Questionnaires:** QuestionnaireResponses against their Questionnaire: linkIds, required items, repeats, answer types, option lists and value sets, enableWhen in nested scopes, min/max values and quantities, decimal places, length, regex, occurrences, unit options, reference types, attachment size and type, exclusive options.

## Limitations

Kiln aims for parity with HL7's reference validator. Where it disagrees today:

- **Offline terminology.** Without a terminology server, codes from SNOMED CT, LOINC and other external systems are only checked for membership where a value set enumerates them. Displays and code validity need `--tx`.
- **Reference quirks aren't reproduced.** The Java validator reports every relative-`fullUrl` error in a Bundle at `Bundle.entry[0]`; Kiln reports each at its own entry, which costs location agreement in the bundle suite.
- **Not implemented:** digital signature verification, logical models such as C-CDA, the validator's matchetype test mode, FHIRPath's strict-mode static type checks (about 25 FHIRPath tests), decimals beyond 28 significant digits in FHIRPath, StructureDefinition-specific authoring rules (the `sd` suite) and some Measure and MeasureReport rules.
- **The snapshot generator** covers what profiles in the test suite and common IGs use. Unusual differentials may still differ from the reference publisher's snapshots.
- **FHIR R4 is the focus.** R5 runs from the same engine with the R5 core package and scores lower (see above). R4B and STU3 haven't been measured.

## Reproduce the numbers

```sh
git clone --depth 1 https://github.com/FHIR/fhir-test-cases bench/corpus/fhir-test-cases
cargo run --release -p kiln-fhir-cli --example manifest -- bench/corpus/fhir-test-cases/validator --out bench/out
cargo run --release -p kiln-fhir-cli --example manifest -- bench/corpus/fhir-test-cases/validator --tx https://tx.fhir.org/r4 --out bench/out-tx
cargo run --release -p kiln-fhir-cli --example manifest -- bench/corpus/fhir-test-cases/validator --version 5.0 --out bench/out-r5
cargo run --release -p kiln-fhir --example fhirpath_tests -- ~/.fhir/packages/hl7.fhir.r4.core#4.0.1 bench/corpus/fhir-test-cases/r4/fhirpath/tests-fhir-r4.xml
```

The test cases and packages are downloaded, not committed. The repository's own tests (`cargo test`) use fixtures written for Kiln and need only the R4 core package.

## Kiln Pro

Everything above is free. [Kiln Pro](https://kilnfhir.com/pro/) (£149 per developer, paid once) adds what teams need when Kiln runs in their pipelines and ships inside their products:

- `--report sarif:<file>` for GitHub code scanning, `--report junit:<file>` for GitLab, Jenkins and Azure DevOps, `--report html:<file>` for a report you can attach to a build
- `--write-baseline` and `--baseline`, so a build fails only on issues that weren't there before; `--fail-on warning`
- a commercial licence to use Kiln in proprietary products and services without the AGPL's obligations

```sh
kiln licence install <key>     # or set KILN_LICENSE in CI
kiln validate fhir/ --baseline kiln-baseline.json --report sarif:kiln.sarif
```

Keys are Ed25519-signed and checked offline; nothing phones home.

## Licence and credits

Kiln is licensed under the GNU Affero General Public License v3.0 or later. A commercial licence is available as part of [Kiln Pro](https://kilnfhir.com/pro/). Commits before the switch to the AGPL (30 November 2026) were published under the MIT licence. It includes a table derived from the UCUM specification: *this product includes all or a portion of the UCUM table, UCUM codes, and UCUM definitions or is derived from it, subject to a license from Regenstrief Institute, Inc. and The UCUM Organization* ([terms](https://ucum.org/trac/wiki/TermsOfUse)). The canonical-to-package table comes from the [FHIR IG registry](https://github.com/FHIR/ig-registry). FHIR® is the registered trademark of Health Level Seven International; Kiln is not affiliated with or endorsed by HL7.
