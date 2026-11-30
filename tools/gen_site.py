#!/usr/bin/env python3
"""Generate the tool pages that share the browser workbench (web/fhirpath/, web/convert/) from
web/index.html, and web/sitemap.xml. Run after editing web/index.html:  python3 tools/gen_site.py"""
import re
from pathlib import Path

WEB = Path(__file__).resolve().parent.parent / "web"
SITE = "https://kilnfhir.com/"

home = (WEB / "index.html").read_text()


def head_meta(html, title, desc, path):
    html = re.sub(r"<title>.*?</title>", f"<title>{title}</title>", html, count=1, flags=re.S)
    html = re.sub(r'<meta name="description" content="[^"]*">', f'<meta name="description" content="{desc}">', html, count=1)
    html = re.sub(r'<link rel="canonical" href="[^"]*">', f'<link rel="canonical" href="{SITE}{path}">', html, count=1)
    html = re.sub(r'<meta property="og:url" content="[^"]*">', f'<meta property="og:url" content="{SITE}{path}">', html, count=1)
    html = re.sub(r'<meta property="og:title" content="[^"]*">', f'<meta property="og:title" content="{title}">', html, count=1)
    html = re.sub(r'<meta property="og:description" content="[^"]*">', f'<meta property="og:description" content="{desc}">', html, count=1)
    return html


def derive(path, mode, title, desc, h1, lede, example, about):
    html = head_meta(home, title, desc, path)
    for a, b in [('href="style.css"', 'href="../style.css"'), ('src="app.js"', 'src="../app.js"'),
                 ('href="pro/"', 'href="../pro/"'), ('href="./"', 'href="../"'),
                 ('href="fhirpath/"', 'href="../fhirpath/"'), ('href="convert/"', 'href="../convert/"'),
                 ('href="vs-hl7-validator/"', 'href="../vs-hl7-validator/"')]:
        html = html.replace(a, b)
    html = html.replace("<body>", f'<body data-mode="{mode}">', 1)
    html = re.sub(r'<h1 class="intro-title">.*?</h1>', f'<h1 class="intro-title">{h1}</h1>', html, count=1, flags=re.S)
    html = re.sub(r'<p class="intro-lede">.*?</p>', f'<p class="intro-lede">{lede}</p>', html, count=1, flags=re.S)
    html = html.replace(' selected>', '>').replace(f'<option value="{example}">', f'<option value="{example}" selected>')
    html = re.sub(r'<section class="about">.*?</section>', about.strip(), html, count=1, flags=re.S)
    out = WEB / path
    out.mkdir(parents=True, exist_ok=True)
    (out / "index.html").write_text(html)


FHIRPATH_ABOUT = """
<section class="about">
    <div class="col">
      <h2>What it evaluates</h2>
      <p>The full FHIRPath grammar: paths, filtering with <code>where()</code> and <code>select()</code>, the collection, string, math, date and type functions, <code>iif()</code>, <code>aggregate()</code>, quantities with UCUM units, and the FHIR additions such as <code>resolve()</code> inside Bundles, <code>extension(url)</code>, <code>ofType()</code> and the <code>%resource</code> and <code>%rootResource</code> variables. Each result shows its FHIR type.</p>
    </div>
    <div class="col">
      <h2>How it is measured</h2>
      <p>The engine passes <strong>95.5%</strong> of HL7's official R4 FHIRPath test suite (1,060 of 1,110 tests) and 94.5% of the R5 suite. It is the same engine Kiln uses to check every invariant in the FHIR specification and in profiles while it validates.</p>
    </div>
    <div class="col">
      <h2>Outside the browser</h2>
<pre class="cmd">kiln fhirpath "Patient.name.given" patient.json

import { createValidator } from "kiln-fhir";
const kiln = await createValidator();
kiln.fhirpath("Patient.name.given", patient);</pre>
      <p>The <a href="https://github.com/Huckcity/kiln/releases">command line</a> and the <a href="https://github.com/Huckcity/kiln/tree/main/npm">npm package</a> evaluate the same way.</p>
    </div>
  </section>
  <section class="cheats" aria-labelledby="cheats-h">
    <h2 id="cheats-h">FHIRPath examples</h2>
    <p>Select an example to run it against the matching resource above.</p>
    <table>
      <thead><tr><th>Expression</th><th>Returns</th></tr></thead>
      <tbody>
        <tr><td><code>Patient.name.where(use = 'official').given.first()</code></td><td>The first given name on the official name</td></tr>
        <tr><td><code>Patient.name.select(given.first() + ' ' + family)</code></td><td>Each name as one string</td></tr>
        <tr><td><code>Patient.telecom.where(system = 'phone').value</code></td><td>Every phone number</td></tr>
        <tr><td><code>Patient.birthDate &lt; today()</code></td><td><code>true</code> when the birth date is in the past</td></tr>
        <tr><td><code>Patient.identifier.exists(system = 'urn:oid:2.16.840.1.113883.2.1.4.1')</code></td><td>Whether the patient has an NHS number</td></tr>
        <tr><td><code>iif(Patient.active, 'active', 'inactive')</code></td><td>A string chosen by a condition</td></tr>
        <tr><td><code>Patient.children().ofType(HumanName).count()</code></td><td>How many child elements are HumanNames</td></tr>
        <tr><td><code>Patient.descendants().count()</code></td><td>How many elements the resource has in total</td></tr>
        <tr><td><code>Patient.name.first().family.upper()</code></td><td>The family name in capitals</td></tr>
        <tr><td><code>(1 | 2 | 3).aggregate($this + $total, 0)</code></td><td><code>6</code>: a running total over a collection</td></tr>
        <tr><td><code>Bundle.entry.resource.ofType(Composition).subject.resolve().name.family</code></td><td>In the "Document bundle" example, the family name of the patient the document is about, by following the reference</td></tr>
        <tr><td><code>Observation.value.ofType(Quantity).value</code></td><td>In the Observation example, the number in a Quantity value</td></tr>
      </tbody>
    </table>
  </section>
"""

CONVERT_ABOUT = """
<section class="about">
    <div class="col">
      <h2>What it converts</h2>
      <p>Any FHIR R4 resource between the JSON and XML formats, in either direction, including primitive extensions and ids (the <code>_element</code> form in JSON), XHTML narrative, contained resources and Bundles. The output follows the element order of the specification.</p>
    </div>
    <div class="col">
      <h2>How it is measured</h2>
      <p>Every one of the 1,135 XML examples in the FHIR R4 specification converts to JSON identical to the official JSON version (comparing everything except <code>meta</code>, where the two publications differ, and narrative whitespace). The conversion runs in your browser; the resource never leaves your machine.</p>
    </div>
    <div class="col">
      <h2>Outside the browser</h2>
<pre class="cmd">kiln convert patient.xml patient.json
kiln convert bundle.json bundle.xml</pre>
      <p>The <a href="https://github.com/Huckcity/kiln/releases">command line</a> converts whole files, and the <a href="https://github.com/Huckcity/kiln/tree/main/npm">npm package</a> has <code>convert(resource, "xml")</code>.</p>
    </div>
  </section>
"""

derive(
    "fhirpath/", "fhirpath",
    "FHIRPath tester online: evaluate FHIRPath expressions on FHIR resources | Kiln",
    "Evaluate FHIRPath expressions against FHIR R4 resources in your browser, with typed results. The engine passes 95.5% of the official FHIRPath tests. Free, nothing uploaded.",
    "FHIRPath tester",
    "Type an expression and see what it returns against a FHIR resource, with each result's type. It runs in your browser, so nothing is uploaded.",
    "patient-valid.json", FHIRPATH_ABOUT,
)
derive(
    "convert/", "convert",
    "FHIR XML to JSON converter (and JSON to XML) online | Kiln",
    "Convert FHIR R4 resources between XML and JSON in your browser. Matches the official JSON for all 1,135 R4 XML examples. Free, nothing uploaded.",
    "FHIR XML and JSON converter",
    "Paste a resource in either format and get the other one, following the specification's rules for primitives, extensions and narrative. It runs in your browser, so nothing is uploaded.",
    "questionnaire-response.xml", CONVERT_ABOUT,
)

pages = ["", "fhirpath/", "convert/", "vs-hl7-validator/", "pro/", "pro/terms.html", "pro/privacy.html"]
urls = "\n".join(f"  <url><loc>{SITE}{p}</loc></url>" for p in pages if (WEB / (p or "index.html")).exists() or (WEB / p / "index.html").exists())
(WEB / "sitemap.xml").write_text(f'<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n{urls}\n</urlset>\n')
(WEB / "robots.txt").write_text(f"User-agent: *\nAllow: /\n\nSitemap: {SITE}sitemap.xml\n")
print("generated fhirpath/, convert/, sitemap.xml, robots.txt")
