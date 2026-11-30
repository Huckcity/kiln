# Kiln status

Kiln is a standalone FHIR validator in Rust: parser (JSON/XML), FHIRPath engine, snapshot
generator, validator, terminology (local + FHIR terminology server), CLI, `$validate` server,
WebAssembly build and browser app, GitHub Action.

## Final judged numbers (release candidate, 30 Nov 2026)

| Judge | Result |
|---|---|
| fhir-test-cases validator manifest, R4, offline (898 steps) | 82.7% same verdict, 74.5% same error count, 72.5% same error locations |
| same, with tx.fhir.org | 84.5% / 74.8% / 72.8% |
| same, R5 (478 steps) | 75.9% / 65.7% / 59.4% |
| Firely SDK on its 167 steps | Kiln 85.0% verdict vs Firely 69.5% |
| .NET validator (brianpos) on its 71 steps | Kiln 95.8% verdict vs 91.5% |
| FHIRPath tests-fhir-r4.xml | 1,060 / 1,110 (95.5%) |
| FHIRPath tests-fhir-r5.xml | 1,199 / 1,269 (94.5%) |
| R4 XML examples → JSON vs HL7's JSON | 1,135 / 1,135 identical |
| All 2,912 R4 examples | 7–8 s on 16 threads; single resource 40–70 ms end to end |

Per-suite tables: `docs/results/`.

## Judged numbers log (R4 manifest, offline unless noted)

| Step | Verdict | Count | Locations |
|---|---|---|---|
| validator core, no snapshots | 70.0% | 58.4% | 51.7% |
| snapshot generation | 72.8% | 63.1% | 60.2% |
| QuestionnaireResponse validation | 77.1% | 67.3% | 63.6% |
| profile-element, type-profile children, slice cardinality | 77.6% | 68.3% | 65.0% |
| aggregation, bundle rules | 78.2% | 69.3% | 66.4% |
| lenient JSON, format checks | 79.0% | 70.3% | 67.5% |
| questionnaire scopes and constraints | 79.7% | 71.2% | 68.7% |
| extension rules, native contained check, examples mode | 80.4% | 72.3% | 70.2% |
| SDC questionnaire checks, attachment size | 82.3% | 73.9% | 71.8% |
| quantity limits, context-resolved target profiles, slicing fixes | 82.7% | 74.5% | 72.5% |

## Where the remaining disagreements are

- Terminology without a server (SNOMED CT / LOINC displays and codes): use `--tx`.
- `bundle`: the Java validator reports all relative-fullUrl errors at `Bundle.entry[0]`.
- `sd` (StructureDefinition authoring rules), `measure`, `dsig` (signatures), `logical` (C-CDA),
  `matchetype` mode: not implemented or partial.
- FHIRPath strict-mode static type checking (~25 tests) and >28-digit decimals (~13 tests).

## Next steps

1. Head-to-head run time against the HL7 Java validator on the same machine (needs the jar run locally).
2. FHIRPath static type checker (also enables SearchParameter/invariant expression checks in the `sd` suite).
3. StructureDefinition authoring checks; Measure/MeasureReport rules.
4. R5-specific rules and an R4B run.

## How to run the judges

See "Reproduce the numbers" in the README. Packages are cached in `bench/package-cache`
(`KILN_PACKAGE_CACHE`), terminology responses in `bench/tx-cache`.
