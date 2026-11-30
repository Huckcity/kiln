export interface Issue {
  severity: "fatal" | "error" | "warning" | "information";
  code: string;
  message: string;
  path: string;
  line: number;
  col: number;
  rule: string;
}

export interface ValidationResult {
  valid: boolean;
  issues: Issue[];
  /** The result as a FHIR OperationOutcome. */
  outcome: { resourceType: "OperationOutcome"; issue: unknown[] };
  ms: number;
}

export interface ValidatorOptions {
  /** Load the bundled terminology and extension definitions (default true). */
  terminology?: boolean;
  /** Extra FHIR npm packages (.tgz bytes), e.g. an implementation guide. */
  packages?: Uint8Array[];
  /** Extra conformance resources (StructureDefinition, ValueSet, CodeSystem...) as objects or JSON/XML text. */
  resources?: Array<string | object>;
  /** Report best-practice recommendations as warnings. */
  bestPractice?: boolean;
}

export interface Validator {
  packages: string[];
  validate(resource: string | object, options?: { profiles?: string[] }): ValidationResult;
  fhirpath(expression: string, resource?: string | object): Array<{ type: string; value: unknown }>;
  convert(resource: string | object, to: "json" | "xml"): string;
  profiles(): string[];
}

export function createValidator(options?: ValidatorOptions): Promise<Validator>;
