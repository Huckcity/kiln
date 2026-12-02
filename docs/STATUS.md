# Kiln status

Kiln is a standalone FHIR validator in Rust: parser (JSON/XML), FHIRPath engine, snapshot
generator, validator, terminology (local + FHIR terminology server), CLI, `$validate` server,
WebAssembly build and browser app, GitHub Action.

## Distribution

- Release binaries for 5 platforms (`release.yml` on `v*` tags).
- Container: `ghcr.io/huckcity/kiln` (amd64 + arm64, public, distroless, `serve` on 8080, `/packages` volume),
  built by the `image` job from the release's musl binaries (`docker/Dockerfile`).
- crates.io: `kiln-fhir` (library) and `kiln-fhir-cli` (binary `kiln`; `kiln-cli` is taken). The `crates`
  job publishes by crates.io trusted publishing (OIDC, `rust-lang/crates-io-auth-action`) when the repo
  variable `PUBLISH_CRATES` is `true` (set). 0.1.3 was published by hand on 30 Nov 2026; trusted publishers
  (Huckcity/kiln, release.yml) are configured on both crates.
- npm: `kiln-fhir` (WebAssembly build + R4 core/terminology bundles, `createValidator()`, `npx kiln-fhir`),
  source in `npm/`. The `npm` job publishes by npm trusted
  publishing (OIDC, `--provenance`) when the repo variable `PUBLISH_NPM` is `true` (set). 0.1.3 was
  published by hand on 30 Nov 2026 and the trusted publisher (Huckcity/kiln, release.yml) is configured.
- GitHub Action: `Huckcity/kiln-action@v1` (separate repo, as the Marketplace requires; keep its
  action.yml identical to this repo's). Listing on the Marketplace needs the owner to tick "Publish this
  Action to the GitHub Marketplace" on its release and accept the Marketplace agreement.
- Site pages: `/`, `/fhirpath/`, `/convert/` (generated from `web/index.html` by `tools/gen_site.py`;
  rerun it after editing the home page), `/vs-hl7-validator/`, `/pro/`; `sitemap.xml`, `robots.txt`.
  Search Console Domain property `sc-domain:kilnfhir.com` verified 30 Nov 2026 (TXT record), sitemap submitted.
- fhir-test-cases: Kiln outcomes PR https://github.com/FHIR/fhir-test-cases/pull/347 (982 outcomes, written
  by `examples/manifest.rs --write-outcomes`). Upstream issue: hapifhir/org.hl7.fhir.core#2916 (bundle
  fullUrl error locations).

## Final judged numbers (release candidate, 30 Nov 2026)

| Judge | Result |
|---|---|
| fhir-test-cases validator manifest, R4, offline (898 steps) | 83.1% same verdict, 74.7% same error count, 72.7% same error locations |
| same, with tx.fhir.org | 84.9% / 75.1% / 73.1% |
| same, R5 (478 steps) | 76.2% / 65.5% / 59.8% |
| Firely SDK on its 167 steps | Kiln 85.6% verdict vs Firely 69.5% |
| .NET validator (brianpos) on its 71 steps | Kiln 95.8% verdict vs 91.5% |
| FHIRPath tests-fhir-r4.xml | 1,060 / 1,110 (95.5%) |
| FHIRPath tests-fhir-r5.xml | 1,199 / 1,269 (94.5%) |
| R4 XML examples → JSON vs HL7's JSON | 1,135 / 1,135 identical |
| HL7 Java validator 7.0.8 on all 2,912 R4 examples, per-file verdict | 93.7% same verdict, 86.5% same error count |
| Speed, all 2,912 R4 examples | Kiln 4.2 s / 1.3 GB vs Java 435 s / 6.2 GB |
| Speed, one resource | Kiln 0.02–0.07 s / 37 MB vs Java 8.9 s / 1.4 GB |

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
| extension contexts (CanonicalResource, datatypes), example URLs, CapabilityStatement checks | 83.1% | 74.7% | 72.7% |

## Licensing and revenue

Kiln is AGPL-3.0-or-later (MIT before 30 Nov 2026). Kiln Pro (£149 per developer, one-off) adds
SARIF/JUnit/HTML reports, baselines, `--fail-on` and a commercial licence. Keys: `KLN1.<payload>.<sig>`,
Ed25519, public key in `crates/kiln-cli/src/licence.rs`, signing key `KILN_LICENCE_SIGNING_KEY` in the
secrets store. Licence service: private repo Huckcity/kiln-licence (Cloudflare Worker), proven end to end
in the ALGD Tests sandbox (payment link plink_1UhStERCupACf0ZE82yxAR2d, £149): pay → claim → install →
Pro features → refund → revoked. **Live since 30 Nov 2026** (Adam approved): ALGD shared account `acct_1UKO7rISCz7PyaP9`, product `prod_VivC00mos9iOj6`, price `price_1UhTLgISCz7PyaP9tfnkdRA4` (£149 one-time), payment link `plink_1UhTLiISCz7PyaP9Wol5ytN9`, webhook `we_1UhTLvISCz7PyaP98cE9elg7` → https://kiln.algd.store/api/stripe; service health at https://kiln.algd.store/api/health. Keys are emailed from licence@kilnfhir.com (Cloudflare Email Sending) and resent from https://kiln.algd.store/lost; support@ / hello@ / licence@kilnfhir.com forward to adam@algd.store. Site: https://kilnfhir.com (GitHub Pages custom domain, registered 30 Nov 2026 via Cloudflare Registrar, auto-renew).

## Where the remaining disagreements are

- Terminology without a server (SNOMED CT / LOINC displays and codes): use `--tx`.
- `bundle`: the Java validator reports all relative-fullUrl errors at `Bundle.entry[0]`.
- `sd` (StructureDefinition authoring rules), `measure`, `dsig` (signatures), `logical` (C-CDA),
  `matchetype` mode: not implemented or partial.
- FHIRPath strict-mode static type checking (~25 tests) and >28-digit decimals (~13 tests).

## Next steps

1. Follow fhir-test-cases#347 and org.hl7.fhir.core#2916; regenerate outcomes after engine changes.
2. Watch the first sales: Stripe events → claim → email (new domain mail may land in spam for a day or two: Fastmail's URIBL_ZRD new-domain rule).
3. FHIRPath static type checker (also enables SearchParameter/invariant expression checks in the `sd` suite).
4. StructureDefinition authoring checks; Measure/MeasureReport rules.
5. R5-specific rules and an R4B run.

## How to run the judges

See "Reproduce the numbers" in the README. Packages are cached in `bench/package-cache`
(`KILN_PACKAGE_CACHE`), terminology responses in `bench/tx-cache`.

## Community Outreach (2026-12-02)

- Commented on `aktin/fhir-prototype#9` (offline hospital DWH validation without terminology server): https://github.com/aktin/fhir-prototype/issues/9#issuecomment-7344801980
