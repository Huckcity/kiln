# Kiln vs reference validator — fhir-test-cases manifest, FHIR 4.0

Agreement with the Java reference validator's expected outcomes (errors only unless noted).

| Suite | Steps | Same verdict | Same error count | Same error locations | Same warning count |
|---|---|---|---|---|---|
| api | 5 | 20.0% | 20.0% | 20.0% | 80.0% |
| bundle | 40 | 77.5% | 35.0% | 30.0% | 45.0% |
| dsig | 13 | 76.9% | 61.5% | 61.5% | 38.5% |
| extensions | 31 | 83.9% | 77.4% | 74.2% | 90.3% |
| fmt | 16 | 93.8% | 81.2% | 68.8% | 100.0% |
| general | 83 | 88.0% | 83.1% | 78.3% | 84.3% |
| general (profile) | 10 | 70.0% | 70.0% | 70.0% | 100.0% |
| invariants | 6 | 50.0% | 33.3% | 33.3% | 50.0% |
| invariants (profile) | 3 | 33.3% | 0.0% | 0.0% | 0.0% |
| json5 | 8 | 100.0% | 75.0% | 62.5% | 100.0% |
| logical | 4 | 50.0% | 50.0% | 50.0% | 25.0% |
| matchetype | 40 | 97.5% | 97.5% | 95.0% | 95.0% |
| measure | 31 | 77.4% | 61.3% | 61.3% | 58.1% |
| package-versioning | 12 | 66.7% | 66.7% | 66.7% | 50.0% |
| profile | 134 | 91.0% | 88.1% | 87.3% | 82.1% |
| profile (profile) | 99 | 74.7% | 65.7% | 64.6% | 88.9% |
| questionnaire | 109 | 77.1% | 72.5% | 69.7% | 69.7% |
| references | 27 | 66.7% | 59.3% | 59.3% | 77.8% |
| scoring | 1 | 0.0% | 0.0% | 0.0% | 100.0% |
| sd | 19 | 73.7% | 47.4% | 47.4% | 36.8% |
| security | 6 | 66.7% | 66.7% | 50.0% | 100.0% |
| shc | 5 | 80.0% | 60.0% | 60.0% | 40.0% |
| shc (profile) | 4 | 75.0% | 75.0% | 75.0% | 50.0% |
| tx | 56 | 55.4% | 41.1% | 41.1% | 44.6% |
| tx-advanced | 5 | 40.0% | 40.0% | 40.0% | 20.0% |
| tx-knowledge | 95 | 98.9% | 98.9% | 98.9% | 45.3% |
| versions | 1 | 100.0% | 100.0% | 100.0% | 0.0% |
| xhtml | 15 | 93.3% | 93.3% | 93.3% | 66.7% |
| xhtml (profile) | 9 | 44.4% | 44.4% | 44.4% | 66.7% |
| xver | 10 | 50.0% | 20.0% | 0.0% | 40.0% |
| xver (profile) | 1 | 0.0% | 0.0% | 0.0% | 100.0% |
| **All** | 898 | 80.4% | 72.3% | 70.2% | 69.9% |

Head to head on the steps that have a Firely SDK outcome:

| Validator | Steps | Same verdict | Same error count | Same error locations | Same warning count |
|---|---|---|---|---|---|
| Kiln | 167 | 83.8% | 75.4% | 73.7% | 82.0% |
| Firely SDK (current) | 167 | 69.5% | 56.3% | 50.3% | 63.5% |

Head to head on the steps that have an outcome from Brian Postlethwaite's .NET validator:

| Validator | Steps | Same verdict | Same error count | Same error locations | Same warning count |
|---|---|---|---|---|---|
| Kiln | 71 | 77.5% | 73.2% | 70.4% | 76.1% |
| .NET validator (brianpos) | 71 | 91.5% | 81.7% | 33.8% | 91.5% |

Skipped (non-FHIR formats / logical models / no expected outcome): 29. Wall time 10.0s, Kiln validation time 2913 ms.
