#!/usr/bin/env python3
"""Generate crates/kiln/data/ucum.tsv from ucum-essence.xml.

Usage: tools/gen_ucum.py path/to/ucum-essence.xml
Columns: kind code metric value unit_expr special property
  kind: P (prefix), B (base unit), U (unit)
"""
import sys, xml.etree.ElementTree as ET
ns = {'u': 'http://unitsofmeasure.org/ucum-essence'}
root = ET.parse(sys.argv[1]).getroot()
out = ["# Derived from the UCUM table (ucum-essence.xml, version %s). This product includes all or a portion of the UCUM table," % root.get('version'),
       "# UCUM codes, and UCUM definitions or is derived from it, subject to a license from Regenstrief Institute, Inc. and The UCUM Organization.",
       "# See https://ucum.org/trac/wiki/TermsOfUse"]
for p in root.findall('u:prefix', ns):
    out.append("\t".join(["P", p.get('Code'), "1", p.find('u:value', ns).get('value'), "", "0", ""]))
for b in root.findall('u:base-unit', ns):
    out.append("\t".join(["B", b.get('Code'), "1", "1", "", "0", b.find('u:property', ns).text or ""]))
for u in root.findall('u:unit', ns):
    v = u.find('u:value', ns)
    special = u.get('isSpecial') == 'yes'
    fn = v.find('u:function', ns)
    if special and fn is not None:
        expr = fn.get('Unit'); val = fn.get('value'); special_name = fn.get('name')
    else:
        expr = v.get('Unit') or ''; val = v.get('value') or '1'; special_name = ''
    if u.get('isArbitrary') == 'yes':
        special_name = 'arbitrary'
    out.append("\t".join(["U", u.get('Code'), "1" if u.get('isMetric') == 'yes' else "0", val, expr, special_name or "0", (u.find('u:property', ns).text or '').strip()]))
print("\n".join(out))
