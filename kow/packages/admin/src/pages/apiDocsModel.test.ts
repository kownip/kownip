import { expect, test } from 'vitest'
import {
  collectOperations,
  describeSchema,
  filterOperations,
  groupOf,
  groupOperations,
  paragraphs,
  resolveOperation,
  schemaTypeLine,
  type OpenApiDoc,
} from './apiDocsModel'

/* ---------------------------------- grouping ---------------------------------- */

test('groupOf derives the resource noun from the path', () => {
  expect(groupOf('/healthz')).toBe('health')
  expect(groupOf('/metrics')).toBe('metrics')
  expect(groupOf('/api/v1/admin/dashboard')).toBe('dashboard')
  expect(groupOf('/api/v1/libraries')).toBe('libraries')
  expect(groupOf('/api/v1/libraries/{id}/movies')).toBe('movies')
  expect(groupOf('/api/v1/series/{id}')).toBe('series')
  expect(groupOf('/api/v1/seasons/{id}/episodes')).toBe('episodes')
  expect(groupOf('/api/v1/continue-watching')).toBe('continue')
  expect(groupOf('/images/movies/{id}/poster')).toBe('images')
  expect(groupOf('/video/{token}/{path}')).toBe('media')
})

test('collectOperations lists every method in a stable order and tags each group', () => {
  const doc: OpenApiDoc = {
    paths: {
      '/api/v1/jobs': { get: { operationId: 'listJobs', tags: ['admin'] } },
      '/api/v1/libraries': {
        post: { operationId: 'createLibrary' },
        get: { operationId: 'listLibraries' },
      },
    },
  }
  const ops = collectOperations(doc)
  expect(ops.map((o) => `${o.method} ${o.path}`)).toEqual([
    'get /api/v1/jobs',
    'get /api/v1/libraries',
    'post /api/v1/libraries',
  ])
  expect(ops[0]?.group).toBe('jobs')
  expect(ops[0]?.tags).toEqual(['admin'])
})

test('groupOperations keeps the fixed group order and drops empty groups', () => {
  const doc: OpenApiDoc = {
    paths: {
      '/api/v1/jobs': { get: { operationId: 'listJobs' } },
      '/healthz': { get: { operationId: 'getHealth' } },
    },
  }
  const groups = groupOperations(collectOperations(doc))
  expect(groups.map((g) => `${g.label}:${g.operations.map((o) => o.operationId).join(',')}`)).toEqual([
    'Health:getHealth',
    'Jobs:listJobs',
  ])
})

/* ---------------------------------- search ---------------------------------- */

test('filterOperations matches path, id, summary and description case-insensitively', () => {
  const doc: OpenApiDoc = {
    paths: {
      '/api/v1/jobs/{id}': {
        get: { operationId: 'getJob', summary: 'Get a job', description: 'The job.' },
      },
      '/api/v1/libraries': { get: { operationId: 'listLibraries', summary: 'List libraries' } },
    },
  }
  const ops = collectOperations(doc)
  expect(filterOperations(ops, 'JOB').map((o) => o.operationId)).toEqual(['getJob'])
  expect(filterOperations(ops, 'libraries').map((o) => o.operationId)).toEqual(['listLibraries'])
  expect(filterOperations(ops, 'get a').map((o) => o.operationId)).toEqual(['getJob'])
  expect(filterOperations(ops, '').length).toBe(2)
  expect(filterOperations(ops, 'nope').length).toBe(0)
})

/* ---------------------------------- schema flattening ---------------------------------- */

test('describeSchema flattens objects with required, enum and array into a tree', () => {
  const doc: OpenApiDoc = { components: { schemas: {} } }
  const node = describeSchema(
    {
      type: 'object',
      required: ['id'],
      properties: {
        id: { type: 'string' },
        kind: { type: 'string', enum: ['movies', 'shows'] },
        tags: { type: 'array', items: { type: 'string' } },
      },
    },
    doc,
  )
  expect(node.kind).toBe('object')
  if (node.kind !== 'object') throw new Error('expected object')
  expect(node.props.map((p) => [p.name, p.required])).toEqual([
    ['id', true],
    ['kind', false],
    ['tags', false],
  ])
  const kind = node.props[1]?.node
  expect(kind).toMatchObject({ kind: 'leaf', type: 'string', meta: ['enum: movies, shows'] })
  const tags = node.props[2]?.node
  expect(tags).toMatchObject({ kind: 'array', items: { kind: 'leaf', type: 'string' } })
})

test('describeSchema resolves $ref against components and records the name', () => {
  const doc: OpenApiDoc = {
    components: {
      schemas: {
        Library: {
          type: 'object',
          properties: { name: { type: 'string' } },
        },
      },
    },
  }
  const node = describeSchema({ $ref: '#/components/schemas/Library' }, doc)
  expect(node).toMatchObject({ kind: 'ref', name: 'Library' })
  if (node.kind !== 'ref') throw new Error('expected ref')
  expect(node.target).toMatchObject({ kind: 'object' })
})

test('describeSchema stops a reference cycle and shows the name only', () => {
  const doc: OpenApiDoc = {
    components: {
      schemas: {
        A: { type: 'object', properties: { b: { $ref: '#/components/schemas/B' } } },
        B: { type: 'object', properties: { a: { $ref: '#/components/schemas/A' } } },
      },
    },
  }
  const a = describeSchema({ $ref: '#/components/schemas/A' }, doc)
  if (a.kind !== 'ref' || a.target?.kind !== 'object') throw new Error('expected ref to object')
  const b = a.target.props[0]?.node
  if (b?.kind !== 'ref' || b.target?.kind !== 'object') throw new Error('expected ref to object')
  const backToA = b.target.props[0]?.node
  expect(backToA).toMatchObject({ kind: 'ref', name: 'A', target: null })
})

test('describeSchema renders a oneOf union and a typed additionalProperties map', () => {
  const doc: OpenApiDoc = { components: { schemas: {} } }
  const union = describeSchema({ oneOf: [{ type: 'string' }, { type: 'null' }] }, doc)
  expect(union.kind).toBe('union')
  if (union.kind !== 'union') throw new Error('expected union')
  expect(union.label).toBe('one of')
  expect(union.variants.length).toBe(2)

  const map = describeSchema({ type: 'object', additionalProperties: { type: 'string' } }, doc)
  expect(map).toMatchObject({ kind: 'object', props: [], additional: { kind: 'leaf', type: 'string' } })
})

test('schemaTypeLine summarises a leaf, array and ref', () => {
  const doc: OpenApiDoc = {
    components: { schemas: { Job: { type: 'object' } } },
  }
  expect(schemaTypeLine({ kind: 'leaf', type: 'integer', meta: ['format: int64', 'default: 10'] })).toBe(
    'integer · format: int64 · default: 10',
  )
  expect(schemaTypeLine({ kind: 'array', items: { kind: 'ref', name: 'Job', target: null } })).toBe('array of Job')
  expect(schemaTypeLine({ kind: 'ref', name: 'Job', target: null })).toBe('Job')
  void doc
})

/* ---------------------------------- resolving one operation ---------------------------------- */

const fixture: OpenApiDoc = {
  info: { title: 'Test API', version: '1.0.0' },
  servers: [{ url: 'http://localhost:9' }],
  paths: {
    '/api/v1/jobs/{id}': {
      parameters: [{ $ref: '#/components/parameters/Id' }],
      get: {
        operationId: 'getJob',
        summary: 'Get a job',
        tags: ['admin'],
        parameters: [{ name: 'verbose', in: 'query', schema: { type: 'boolean', default: false } }],
        responses: {
          '200': {
            description: 'The job.',
            content: { 'application/json': { schema: { $ref: '#/components/schemas/Job' } } },
          },
          '404': { $ref: '#/components/responses/NotFound' },
        },
      },
      post: {
        operationId: 'createJob',
        summary: 'Create a job',
        tags: ['admin'],
        'x-status': 'proposed',
        requestBody: { required: true, content: { 'application/json': { schema: { $ref: '#/components/schemas/JobCreate' } } } },
        responses: { '201': { description: 'Created.' } },
      },
    },
  },
  components: {
    parameters: { Id: { name: 'id', in: 'path', required: true, schema: { type: 'string' } } },
    responses: { NotFound: { description: 'Not found.', content: { 'application/json': { schema: { $ref: '#/components/schemas/Error' } } } } },
    schemas: {
      Error: { type: 'object', required: ['error'], properties: { error: { type: 'object' } } },
      Job: {
        type: 'object',
        required: ['id', 'state'],
        properties: {
          id: { type: 'string' },
          state: { type: 'string', enum: ['running', 'succeeded'] },
          tags: { type: 'array', items: { type: 'string' } },
        },
      },
      JobCreate: { type: 'object', required: ['name'], properties: { name: { type: 'string', minLength: 1 } } },
    },
  },
}

test('resolveOperation merges path and operation parameters and resolves refs', () => {
  const op = resolveOperation(fixture, 'getJob')
  expect(op).not.toBeNull()
  expect(op?.parameters.map((p) => `${p.name}:${p.in}:${p.required}`)).toEqual([
    'id:path:true',
    'verbose:query:false',
  ])
})

test('resolveOperation resolves request bodies and responses, sorted by status', () => {
  const op = resolveOperation(fixture, 'getJob')
  expect(op?.requestBody).toBeNull()
  expect(op?.responses.map((r) => r.status)).toEqual(['200', '404'])
  const notFound = op?.responses[1]
  expect(notFound?.node).toMatchObject({ kind: 'ref', name: 'Error' })

  const create = resolveOperation(fixture, 'createJob')
  expect(create?.requestBody).toMatchObject({ required: true, node: { kind: 'ref', name: 'JobCreate' } })
  expect(create?.status).toBe('proposed')
})

test('resolveOperation returns null for an unknown operation id', () => {
  expect(resolveOperation(fixture, 'nope')).toBeNull()
})

/* ---------------------------------- prose ---------------------------------- */

test('paragraphs splits a block scalar on blank lines', () => {
  expect(paragraphs('One line.\n\nSecond paragraph.\n')).toEqual(['One line.', 'Second paragraph.'])
  expect(paragraphs('')).toEqual([])
})
