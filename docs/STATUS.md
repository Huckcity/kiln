# Kiln status

## Judged numbers log (fhir-test-cases validator manifest, FHIR 4.0)

| Step | Verdict | Error count | Error locations | Notes |
|---|---|---|---|---|
| baseline | 70.0% | 58.4% | 51.7% | validator core, no snapshot generation |
| snapshots | 72.8% | 63.1% | 60.2% | differential → snapshot generation |
| questionnaire | 77.1% | 67.3% | 63.6% | QuestionnaireResponse validation |
| slicing/profiles | 77.6% | 68.3% | 65.0% | profile-element, type-profile children, slice cardinality |
| IG autoload + aggregation | 78.2% | 69.3% | 66.4% | offline (no terminology server) |
| with tx.fhir.org | 80.0% | 69.6% | 66.7% | `--tx https://tx.fhir.org/r4` |
| R5 (first run) | 73.2% | 62.3% | 55.2% | 478 R5 steps, no R5-specific code |

Head to head on the 167 steps with a Firely SDK outcome: Kiln 79.0% same verdict (offline), Firely SDK 55.7%.

Startup: 25–40 ms CLI with core + terminology + extensions + tools packages (lazy package reads).
