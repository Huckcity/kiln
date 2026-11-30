# Kiln vs reference validator — fhir-test-cases manifest, FHIR 5.0

Agreement with the Java reference validator's expected outcomes (errors only unless noted).

| Suite | Steps | Same verdict | Same error count | Same error locations | Same warning count |
|---|---|---|---|---|---|
| api | 6 | 66.7% | 66.7% | 66.7% | 50.0% |
| bundle | 6 | 100.0% | 100.0% | 83.3% | 83.3% |
| extensions | 13 | 76.9% | 76.9% | 61.5% | 69.2% |
| fmt | 22 | 81.8% | 77.3% | 22.7% | 81.8% |
| general | 94 | 88.3% | 77.7% | 71.3% | 61.7% |
| invariants | 4 | 0.0% | 0.0% | 0.0% | 100.0% |
| matchetype | 1 | 100.0% | 100.0% | 100.0% | 100.0% |
| measure | 3 | 0.0% | 0.0% | 0.0% | 33.3% |
| profile | 112 | 75.0% | 70.5% | 69.6% | 91.1% |
| profile (profile) | 66 | 69.7% | 56.1% | 56.1% | 84.8% |
| questionnaire | 5 | 60.0% | 40.0% | 40.0% | 40.0% |
| references | 20 | 75.0% | 60.0% | 55.0% | 80.0% |
| sd | 35 | 51.4% | 31.4% | 20.0% | 80.0% |
| security | 1 | 0.0% | 0.0% | 0.0% | 100.0% |
| shc | 3 | 66.7% | 66.7% | 66.7% | 100.0% |
| tx | 51 | 84.3% | 72.5% | 72.5% | 58.8% |
| tx (profile) | 1 | 100.0% | 100.0% | 100.0% | 100.0% |
| v2 | 4 | 75.0% | 75.0% | 75.0% | 25.0% |
| versions | 1 | 100.0% | 100.0% | 100.0% | 0.0% |
| xhtml | 24 | 79.2% | 54.2% | 41.7% | 100.0% |
| xver | 6 | 100.0% | 83.3% | 83.3% | 83.3% |
| **All** | 478 | 75.9% | 65.7% | 59.4% | 77.0% |

Head to head on the steps that have a Firely SDK outcome:

| Validator | Steps | Same verdict | Same error count | Same error locations | Same warning count |
|---|---|---|---|---|---|
| Kiln | 2 | 50.0% | 50.0% | 50.0% | 50.0% |
| Firely SDK (current) | 2 | 100.0% | 100.0% | 100.0% | 50.0% |

Head to head on the steps that have an outcome from Brian Postlethwaite's .NET validator:

| Validator | Steps | Same verdict | Same error count | Same error locations | Same warning count |
|---|---|---|---|---|---|
| Kiln | 0 | 0.0% | 0.0% | 0.0% | 0.0% |
| .NET validator (brianpos) | 0 | 0.0% | 0.0% | 0.0% | 0.0% |

Skipped (non-FHIR formats / logical models / no expected outcome): 6. Wall time 2.6s, Kiln validation time 1406 ms.
