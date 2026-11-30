# kiln-fhir

FHIR R4 validation and FHIRPath for JavaScript: the [Kiln](https://kilnfhir.com/) validator compiled
to WebAssembly, with the FHIR R4 core definitions, terminology and extensions bundled. No Java, no
server, no network. Runs in Node.js 18+ and in the browser.

```sh
npm install kiln-fhir
```

```js
import { createValidator } from "kiln-fhir";

const kiln = await createValidator();
const result = kiln.validate({
  resourceType: "Patient",
  gender: "femal",
  birthDate: "1990-13-01",
});
console.log(result.valid); // false
for (const i of result.issues) console.log(i.severity, i.path, i.message);

kiln.fhirpath("name.given.first()", patient); // [{ type: "FHIR.string", value: "Ada" }]
kiln.convert(patient, "xml");                  // FHIR XML text
result.outcome;                                // the same result as an OperationOutcome
```

Implementation guides load as FHIR npm packages:

```js
import { readFile } from "node:fs/promises";
const usCore = new Uint8Array(await readFile("hl7.fhir.us.core-7.0.0.tgz"));
const kiln = await createValidator({ packages: [usCore] });
kiln.validate(patient, { profiles: ["http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient"] });
```

There is a small command line too: `npx kiln-fhir patient.json examples/`.

## What it checks

Structure and cardinality, data types and primitive formats, required and extensible bindings
against the bundled code systems and value sets, invariants (a full FHIRPath engine), profiles and
slicing, extensions and their contexts, references and Bundle rules, Questionnaire and
QuestionnaireResponse, and XHTML narrative. Kiln agrees with the HL7 reference validator on 93.7%
of the 2,912 R4 core examples; the methodology and full numbers are in the
[repository](https://github.com/Huckcity/kiln).

This package validates code systems it carries locally (FHIR, HL7 terminology). SNOMED CT, LOINC
and other external code systems need a terminology server, which the native `kiln` binary supports
(`--tx`), along with R4B/R5, parallel validation of whole folders, an HTTP `$validate` server and
the Kiln Pro CI reports. Native binaries: [releases](https://github.com/Huckcity/kiln/releases).

## Licence

AGPL-3.0-or-later. Using Kiln in a closed-source product or service needs a
[Kiln Pro commercial licence](https://kilnfhir.com/pro/).
