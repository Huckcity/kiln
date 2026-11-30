# Kiln vs reference validator — fhir-test-cases manifest, FHIR 4.0

Agreement with the Java reference validator's expected outcomes (errors only unless noted).

| Suite | Steps | Same verdict | Same error count | Same error locations | Same warning count |
|---|---|---|---|---|---|
| api | 5 | 20.0% | 20.0% | 20.0% | 80.0% |
| bundle | 40 | 92.5% | 37.5% | 32.5% | 45.0% |
| dsig | 13 | 76.9% | 61.5% | 61.5% | 38.5% |
| extensions | 31 | 64.5% | 51.6% | 41.9% | 87.1% |
| fmt | 16 | 75.0% | 56.2% | 50.0% | 100.0% |
| general | 83 | 83.1% | 78.3% | 73.5% | 85.5% |
| general (profile) | 10 | 70.0% | 70.0% | 70.0% | 100.0% |
| invariants | 6 | 50.0% | 33.3% | 33.3% | 50.0% |
| invariants (profile) | 3 | 33.3% | 0.0% | 0.0% | 0.0% |
| json5 | 8 | 100.0% | 62.5% | 25.0% | 100.0% |
| logical | 4 | 50.0% | 50.0% | 50.0% | 25.0% |
| matchetype | 40 | 97.5% | 97.5% | 95.0% | 90.0% |
| measure | 31 | 77.4% | 61.3% | 61.3% | 58.1% |
| package-versioning | 12 | 66.7% | 66.7% | 66.7% | 50.0% |
| profile | 134 | 91.8% | 85.1% | 84.3% | 83.6% |
| profile (profile) | 99 | 75.8% | 66.7% | 65.7% | 87.9% |
| questionnaire | 109 | 70.6% | 63.3% | 56.9% | 70.6% |
| references | 27 | 70.4% | 63.0% | 63.0% | 77.8% |
| scoring | 1 | 0.0% | 0.0% | 0.0% | 100.0% |
| sd | 19 | 73.7% | 47.4% | 47.4% | 36.8% |
| security | 6 | 66.7% | 66.7% | 50.0% | 100.0% |
| shc | 5 | 100.0% | 80.0% | 80.0% | 80.0% |
| shc (profile) | 4 | 100.0% | 75.0% | 75.0% | 50.0% |
| tx | 56 | 64.3% | 46.4% | 46.4% | 50.0% |
| tx-advanced | 5 | 40.0% | 40.0% | 40.0% | 20.0% |
| tx-knowledge | 95 | 98.9% | 98.9% | 98.9% | 45.3% |
| versions | 1 | 100.0% | 100.0% | 100.0% | 0.0% |
| xhtml | 15 | 93.3% | 93.3% | 93.3% | 66.7% |
| xhtml (profile) | 9 | 44.4% | 44.4% | 44.4% | 66.7% |
| xver | 10 | 50.0% | 20.0% | 0.0% | 40.0% |
| xver (profile) | 1 | 0.0% | 0.0% | 0.0% | 100.0% |
| **All** | 898 | 80.0% | 69.6% | 66.7% | 70.5% |

Head to head on the steps that have a Firely SDK outcome:

| Validator | Steps | Same verdict | Same error count | Same error locations | Same warning count |
|---|---|---|---|---|---|
| Kiln | 167 | 80.8% | 71.3% | 68.3% | 80.2% |
| Firely SDK (current) | 167 | 55.7% | 55.7% | 55.7% | 67.7% |

Skipped (non-FHIR formats / logical models / no expected outcome): 29. Wall time 9.4s, Kiln validation time 2687 ms.
Terminology server https://tx.fhir.org/r4: 2194 cached, 0 fetched.
