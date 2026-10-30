// The API docs page's model: turns the pinned OpenAPI spec (src/api/openapi.json) into the
// operations, groups and schema trees the page renders. Everything here is pure and unit-tested;
// the page never hand-maintains an endpoint list, and a changed spec only needs `npm run gen:docs`.
//
// The spec's own shape (OpenAPI 3.1) is described with the loosest interfaces we actually read, so
// a regenerated spec that grows a field still renders the parts we know about.

/* ---------------------------------- raw spec shape ---------------------------------- */

export interface OpenApiDoc {
  info?: { title?: string; version?: string; summary?: string; description?: string }
  servers?: { url?: string; description?: string }[]
  paths?: Record<string, PathItem>
  components?: {
    schemas?: Record<string, SchemaObject>
    parameters?: Record<string, ParameterObject>
    responses?: Record<string, ResponseObject>
    requestBodies?: Record<string, RequestBodyObject>
    securitySchemes?: Record<string, unknown>
  }
}

export interface PathItem {
  parameters?: RefOrParameter[]
  get?: OperationObject
  post?: OperationObject
  put?: OperationObject
  patch?: OperationObject
  delete?: OperationObject
}

export interface OperationObject {
  operationId?: string
  summary?: string
  description?: string
  tags?: string[]
  security?: Record<string, string[]>[]
  parameters?: RefOrParameter[]
  requestBody?: RequestBodyObject | { $ref: string }
  responses?: Record<string, ResponseObject | { $ref: string }>
  'x-status'?: string
}

export interface RefOrParameter extends ParameterObject {
  $ref?: string
}

export interface ParameterObject {
  name?: string
  in?: string
  required?: boolean
  description?: string
  allowReserved?: boolean
  schema?: SchemaObject
}

export interface SchemaObject {
  type?: string | string[]
  format?: string
  description?: string
  required?: string[]
  properties?: Record<string, SchemaObject>
  items?: SchemaObject
  additionalProperties?: boolean | SchemaObject
  oneOf?: SchemaObject[]
  anyOf?: SchemaObject[]
  allOf?: SchemaObject[]
  enum?: unknown[]
  const?: unknown
  default?: unknown
  example?: unknown
  examples?: unknown[]
  minimum?: number
  maximum?: number
  minLength?: number
  maxLength?: number
  minItems?: number
  maxItems?: number
  pattern?: string
  nullable?: boolean
  $ref?: string
}

export interface ResponseObject {
  description?: string
  headers?: Record<string, { description?: string; schema?: SchemaObject }>
  content?: Record<string, { schema?: SchemaObject; example?: unknown }>
}

export interface RequestBodyObject {
  required?: boolean
  description?: string
  content?: Record<string, { schema?: SchemaObject }>
}

/* ---------------------------------- operations ---------------------------------- */

const METHODS = ['get', 'post', 'put', 'patch', 'delete'] as const
type Method = (typeof METHODS)[number]

const METHOD_RANK: Record<string, number> = { get: 0, post: 1, put: 2, patch: 3, delete: 4 }

export interface OperationSummary {
  operationId: string
  method: string
  path: string
  summary: string
  description: string
  tags: string[]
  /** `x-status` when the spec marks one (e.g. `proposed`), else null. */
  status: string | null
  group: string
}

/** Every operation in the spec, in a stable order (path, then method in the conventional order). */
export function collectOperations(doc: OpenApiDoc): OperationSummary[] {
  const out: OperationSummary[] = []
  for (const [path, item] of Object.entries(doc.paths ?? {})) {
    for (const method of METHODS) {
      const op = item[method]
      if (!op) continue
      out.push({
        operationId: op.operationId ?? '',
        method,
        path,
        summary: op.summary ?? '',
        description: op.description ?? '',
        tags: op.tags ?? [],
        status: op['x-status'] ?? null,
        group: groupOf(path),
      })
    }
  }
  return out.sort((a, b) =>
    a.path === b.path
      ? (METHOD_RANK[a.method] ?? 0) - (METHOD_RANK[b.method] ?? 0)
      : a.path.localeCompare(b.path),
  )
}

/* ---------------------------------- grouping ---------------------------------- */

// Group labels are derived from the path, not hand-listed per endpoint: an endpoint's group is the
// last resource noun in its path, with the two non-JSON surfaces (/images, /video) kept whole.
// `/api/v1/libraries/{id}/movies` is Movies, not Libraries, because `movies` is the last noun.
const GROUPS: { id: string; label: string; segment: string }[] = [
  { id: 'health', label: 'Health', segment: 'healthz' },
  { id: 'metrics', label: 'Metrics', segment: 'metrics' },
  { id: 'dashboard', label: 'Dashboard', segment: 'dashboard' },
  { id: 'libraries', label: 'Libraries', segment: 'libraries' },
  { id: 'jobs', label: 'Jobs', segment: 'jobs' },
  { id: 'activity', label: 'Activity', segment: 'activity' },
  { id: 'movies', label: 'Movies', segment: 'movies' },
  { id: 'series', label: 'Series', segment: 'series' },
  { id: 'episodes', label: 'Episodes', segment: 'episodes' },
  { id: 'items', label: 'Items', segment: 'items' },
  { id: 'continue', label: 'Continue watching', segment: 'continue-watching' },
  { id: 'images', label: 'Images', segment: 'images' },
  { id: 'media', label: 'Media', segment: 'video' },
]

const NOUNS = new Set(GROUPS.map((g) => g.segment))

export function groupOf(path: string): string {
  const segments = path.split('/').filter(Boolean)
  // The non-JSON surfaces are their own resources, before the noun scan.
  if (segments[0] === 'images') return 'images'
  if (segments[0] === 'video') return 'media'
  let group = 'other'
  for (const segment of segments) {
    if (NOUNS.has(segment)) group = GROUPS.find((g) => g.segment === segment)?.id ?? 'other'
  }
  return group
}

export function groupLabel(id: string): string {
  return GROUPS.find((g) => g.id === id)?.label ?? 'Other'
}

export interface OperationGroup {
  id: string
  label: string
  operations: OperationSummary[]
}

/** Groups operations in the fixed group order, dropping empty groups. */
export function groupOperations(operations: OperationSummary[]): OperationGroup[] {
  const byGroup = new Map<string, OperationSummary[]>()
  for (const op of operations) {
    const list = byGroup.get(op.group)
    if (list) list.push(op)
    else byGroup.set(op.group, [op])
  }
  const order = [...GROUPS.map((g) => g.id), 'other']
  return order
    .filter((id) => byGroup.has(id))
    .map((id) => ({ id, label: groupLabel(id), operations: byGroup.get(id) ?? [] }))
}

/* ---------------------------------- search ---------------------------------- */

/** Case-insensitive match against path, operationId, summary and description. */
export function filterOperations(operations: OperationSummary[], query: string): OperationSummary[] {
  const q = query.trim().toLowerCase()
  if (!q) return operations
  return operations.filter((op) =>
    [op.path, op.operationId, op.summary, op.description].some((field) => field.toLowerCase().includes(q)),
  )
}

/* ---------------------------------- schema flattening ---------------------------------- */

export type SchemaNode =
  | { kind: 'leaf'; type: string; meta: string[] }
  | { kind: 'object'; props: SchemaProp[]; additional: SchemaNode | 'none' | null }
  | { kind: 'array'; items: SchemaNode | null }
  | { kind: 'union'; label: string; variants: SchemaNode[] }
  | { kind: 'ref'; name: string; target: SchemaNode | null }
  | { kind: 'empty' }

export interface SchemaProp {
  name: string
  required: boolean
  description: string
  node: SchemaNode
}

const MAX_DEPTH = 10

function componentRef(doc: OpenApiDoc, kind: 'schemas', ref: string): { name: string; value: unknown } | null {
  const prefix = '#/components/'
  if (!ref.startsWith(prefix)) return null
  const rest = ref.slice(prefix.length)
  const slash = rest.indexOf('/')
  if (slash === -1 || rest.slice(0, slash) !== kind) return null
  const name = rest.slice(slash + 1)
  const map = doc.components?.[kind] as Record<string, unknown> | undefined
  const value = map?.[name]
  return value === undefined ? null : { name, value }
}

const showValue = (value: unknown): string => {
  if (typeof value === 'string') return value === '' ? '""' : value
  if (value === null) return 'null'
  if (typeof value === 'number' || typeof value === 'boolean') return String(value)
  return JSON.stringify(value)
}

function leafMeta(schema: SchemaObject): string[] {
  const meta: string[] = []
  if (schema.format) meta.push(`format: ${schema.format}`)
  if (schema.enum) meta.push(`enum: ${schema.enum.map(showValue).join(', ')}`)
  if (schema.const !== undefined) meta.push(`const: ${showValue(schema.const)}`)
  if (schema.default !== undefined) meta.push(`default: ${showValue(schema.default)}`)
  const examples = schema.examples ?? (schema.example !== undefined ? [schema.example] : [])
  if (examples.length) meta.push(`example: ${examples.map(showValue).join(', ')}`)
  const min = schema.minimum !== undefined ? `min: ${schema.minimum}` : null
  const max = schema.maximum !== undefined ? `max: ${schema.maximum}` : null
  if (min || max) meta.push([min, max].filter(Boolean).join(' '))
  const minLen = schema.minLength !== undefined ? `minLength: ${schema.minLength}` : null
  const maxLen = schema.maxLength !== undefined ? `maxLength: ${schema.maxLength}` : null
  if (minLen || maxLen) meta.push([minLen, maxLen].filter(Boolean).join(' '))
  const minItems = schema.minItems !== undefined ? `minItems: ${schema.minItems}` : null
  const maxItems = schema.maxItems !== undefined ? `maxItems: ${schema.maxItems}` : null
  if (minItems || maxItems) meta.push([minItems, maxItems].filter(Boolean).join(' '))
  if (schema.pattern) meta.push(`pattern: ${schema.pattern}`)
  return meta
}

const propDescription = (doc: OpenApiDoc, schema: SchemaObject): string => {
  if (schema.description) return schema.description
  if (schema.$ref) {
    const target = componentRef(doc, 'schemas', schema.$ref)
    return (target?.value as SchemaObject | undefined)?.description ?? ''
  }
  return ''
}

/** Flattens a schema into a render tree, resolving `$ref` with cycle protection and a depth cap. */
export function describeSchema(schema: SchemaObject, doc: OpenApiDoc, seen: string[] = [], depth = 0): SchemaNode {
  if (!schema || typeof schema !== 'object') return { kind: 'empty' }
  if (schema.$ref) {
    const target = componentRef(doc, 'schemas', schema.$ref)
    if (!target) return { kind: 'leaf', type: schema.$ref, meta: [] }
    if (seen.includes(target.name) || depth >= MAX_DEPTH) return { kind: 'ref', name: target.name, target: null }
    return {
      kind: 'ref',
      name: target.name,
      target: describeSchema(target.value as SchemaObject, doc, [...seen, target.name], depth + 1),
    }
  }
  const union = schema.oneOf ?? schema.anyOf ?? schema.allOf
  if (union && union.length) {
    const label = schema.oneOf ? 'one of' : schema.anyOf ? 'any of' : 'all of'
    return { kind: 'union', label, variants: union.map((v) => describeSchema(v, doc, seen, depth + 1)) }
  }
  const typeStr = Array.isArray(schema.type) ? schema.type.join(' | ') : schema.type
  if (typeStr === 'object' || schema.properties || schema.additionalProperties) {
    const props: SchemaProp[] = Object.entries(schema.properties ?? {}).map(([name, value]) => ({
      name,
      required: (schema.required ?? []).includes(name),
      description: propDescription(doc, value),
      node: describeSchema(value, doc, seen, depth + 1),
    }))
    let additional: SchemaNode | 'none' | null = null
    if (schema.additionalProperties === false) additional = 'none'
    else if (schema.additionalProperties === true) additional = { kind: 'leaf', type: 'any', meta: [] }
    else if (schema.additionalProperties) additional = describeSchema(schema.additionalProperties, doc, seen, depth + 1)
    return { kind: 'object', props, additional }
  }
  if (typeStr === 'array' || schema.items) {
    return { kind: 'array', items: schema.items ? describeSchema(schema.items, doc, seen, depth + 1) : null }
  }
  if (typeStr) return { kind: 'leaf', type: typeStr, meta: leafMeta(schema) }
  return { kind: 'empty' }
}

/** A single-line type summary for a table cell: `integer · format: int64 · default: 10`. */
export function schemaTypeLine(node: SchemaNode): string {
  switch (node.kind) {
    case 'leaf': return [node.type, ...node.meta].join(' · ')
    case 'array': return `array of ${node.items ? schemaTypeLine(node.items) : 'unknown'}`
    case 'ref': return node.name
    case 'object': return 'object'
    case 'union': return `${node.label} ${node.variants.map(schemaTypeLine).join(' | ')}`
    case 'empty': return '—'
  }
}

/* ---------------------------------- resolving one operation ---------------------------------- */

export interface ResolvedParam {
  name: string
  in: string
  required: boolean
  description: string
  node: SchemaNode
}

export interface ResolvedResponse {
  status: string
  description: string
  contentType: string | null
  node: SchemaNode | null
}

export interface ResolvedBody {
  required: boolean
  description: string
  contentType: string | null
  node: SchemaNode | null
}

export interface ResolvedOperation extends OperationSummary {
  parameters: ResolvedParam[]
  requestBody: ResolvedBody | null
  responses: ResolvedResponse[]
  /** Unique security scheme names the operation asks for; empty means none. */
  security: string[]
}

function deref<T>(doc: OpenApiDoc, kind: 'parameters' | 'responses' | 'requestBodies', ref: string, depth = 0): T | null {
  if (depth > 4) return null
  const prefix = '#/components/'
  if (!ref.startsWith(prefix)) return null
  const rest = ref.slice(prefix.length)
  const slash = rest.indexOf('/')
  if (slash === -1 || rest.slice(0, slash) !== kind) return null
  const name = rest.slice(slash + 1)
  const value = doc.components?.[kind]?.[name] as unknown
  if (!value || typeof value !== 'object') return null
  if ('$ref' in (value as object)) return deref<T>(doc, kind, (value as { $ref: string }).$ref, depth + 1)
  return value as T
}

const statusRank = (status: string): number => {
  const n = Number(status)
  return Number.isFinite(n) ? n : 1000
}

function rawOperation(doc: OpenApiDoc, operationId: string): { pathItem: PathItem; op: OperationObject; method: Method } | null {
  for (const [, item] of Object.entries(doc.paths ?? {})) {
    for (const method of METHODS) {
      const op = item[method]
      if (op?.operationId === operationId) return { pathItem: item, op, method }
    }
  }
  return null
}

export function resolveOperation(doc: OpenApiDoc, operationId: string): ResolvedOperation | null {
  const summary = collectOperations(doc).find((op) => op.operationId === operationId)
  if (!summary) return null
  const raw = rawOperation(doc, operationId)
  if (!raw) return null
  const { pathItem, op } = raw

  const parameters: ResolvedParam[] = [...(pathItem.parameters ?? []), ...(op.parameters ?? [])]
    .map((entry) => {
      const p = entry.$ref ? deref<ParameterObject>(doc, 'parameters', entry.$ref) : entry
      return p && p.name
        ? {
            name: p.name,
            in: p.in ?? '',
            required: p.required ?? false,
            description: p.description ?? '',
            node: p.schema ? describeSchema(p.schema, doc) : { kind: 'empty' as const },
          }
        : null
    })
    .filter((p): p is ResolvedParam => p !== null)

  const bodyEntry = op.requestBody ? ('$ref' in op.requestBody ? deref<RequestBodyObject>(doc, 'requestBodies', op.requestBody.$ref) : op.requestBody) : null
  const bodyContent = Object.entries(bodyEntry?.content ?? {})[0]
  const requestBody: ResolvedBody | null = bodyEntry
    ? {
        required: bodyEntry.required ?? false,
        description: bodyEntry.description ?? '',
        contentType: bodyContent?.[0] ?? null,
        node: bodyContent?.[1]?.schema ? describeSchema(bodyContent[1].schema as SchemaObject, doc) : null,
      }
    : null

  const responses: ResolvedResponse[] = Object.entries(op.responses ?? {})
    .map(([status, entry]) => {
      const resp = '$ref' in entry ? deref<ResponseObject>(doc, 'responses', entry.$ref) : entry
      const content = Object.entries(resp?.content ?? {})[0]
      return {
        status,
        description: resp?.description ?? '',
        contentType: content?.[0] ?? null,
        node: content?.[1]?.schema ? describeSchema(content[1].schema as SchemaObject, doc) : null,
      }
    })
    .sort((a, b) => statusRank(a.status) - statusRank(b.status) || a.status.localeCompare(b.status))

  const security = (op.security ?? []).flatMap((scheme) => Object.keys(scheme))

  return { ...summary, parameters, requestBody, responses, security }
}

/* ---------------------------------- prose ---------------------------------- */

/** Splits a block-scalar description into paragraphs on blank lines, for honest plain-text rendering. */
export function paragraphs(text: string): string[] {
  return text
    .split(/\n\s*\n/)
    .map((p) => p.trim())
    .filter(Boolean)
}
