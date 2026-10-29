import { afterEach, expect, test } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { ApiDocs } from './ApiDocs'
import type { OpenApiDoc } from './apiDocsModel'

afterEach(() => {
  cleanup()
  restoreMatchMedia()
})

const fixture: OpenApiDoc = {
  info: { title: 'Test API', version: '1.0.0' },
  servers: [{ url: 'http://localhost:9' }],
  paths: {
    '/healthz': {
      get: { operationId: 'getHealth', summary: 'Health check', tags: ['ops'], responses: { '200': { description: 'Healthy.' } } },
    },
    '/api/v1/jobs/{id}': {
      parameters: [{ $ref: '#/components/parameters/Id' }],
      get: {
        operationId: 'getJob',
        summary: 'Get a job',
        tags: ['admin'],
        security: [{ adminToken: [] }],
        parameters: [{ name: 'verbose', in: 'query', schema: { type: 'boolean', default: false } }],
        responses: {
          '200': { description: 'The job.', content: { 'application/json': { schema: { $ref: '#/components/schemas/Job' } } } },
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

function renderPage(entry = '/api-docs') {
  return render(
    <MemoryRouter initialEntries={[entry]}>
      <ApiDocs spec={fixture} />
    </MemoryRouter>,
  )
}

const originalMatchMedia = window.matchMedia
function setPhoneWidth() {
  Object.defineProperty(window, 'matchMedia', {
    configurable: true,
    writable: true,
    value: (query: string) => ({
      matches: true,
      media: query,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    }),
  })
}
function restoreMatchMedia() {
  Object.defineProperty(window, 'matchMedia', { configurable: true, writable: true, value: originalMatchMedia })
}

test('renders the header band, groups and a list of operations with method, path and badges', () => {
  renderPage()
  expect(screen.getByRole('heading', { name: 'API docs', level: 1 })).toBeInTheDocument()
  expect(screen.getByText('Test API')).toBeInTheDocument()
  expect(screen.getByText('v1.0.0')).toBeInTheDocument()

  expect(screen.getByRole('heading', { name: 'Health', level: 2 })).toBeInTheDocument()
  expect(screen.getByRole('heading', { name: 'Jobs', level: 2 })).toBeInTheDocument()
  // both the GET and POST share one path in the Jobs group's list
  const jobsGroup = screen.getByRole('region', { name: 'Jobs' })
  expect(within(jobsGroup).getAllByText('/api/v1/jobs/{id}').length).toBe(2)
  expect(screen.getAllByText('GET').length).toBeGreaterThan(0)
  // surface badges are in the list
  expect(screen.getAllByText('admin').length).toBeGreaterThan(0)
  expect(screen.getByText('ops')).toBeInTheDocument()
  // the proposed operation is flagged in the list
  expect(screen.getByText('proposed')).toBeInTheDocument()
})

test('search filters by path, id or summary and shows the count', () => {
  renderPage()
  const input = screen.getByRole('searchbox', { name: 'Filter operations' })
  expect(screen.getByText('3 of 3')).toBeInTheDocument()

  fireEvent.change(input, { target: { value: 'job' } })
  expect(screen.getByText('2 of 3')).toBeInTheDocument()
  expect(within(screen.getByRole('region', { name: 'Jobs' })).getAllByText('/api/v1/jobs/{id}').length).toBe(2)
  expect(screen.queryByText('/healthz')).not.toBeInTheDocument()

  fireEvent.change(input, { target: { value: 'zzz-nothing' } })
  expect(screen.getByText('0 of 3')).toBeInTheDocument()
  expect(screen.getByText('No operations match “zzz-nothing”.')).toBeInTheDocument()
})

test('selecting by URL renders parameters, responses, a resolved schema and auth', () => {
  renderPage('/api-docs?op=getJob')
  expect(screen.getByRole('heading', { name: 'Get a job' })).toBeInTheDocument()
  const detail = screen.getByRole('region', { name: 'Get a job' })
  expect(within(detail).getByText('getJob')).toBeInTheDocument()
  expect(within(detail).getByText('/api/v1/jobs/{id}')).toBeInTheDocument()

  // parameters table: path id (required) + query verbose
  const table = within(detail).getByRole('table')
  expect(within(table).getByText('id')).toBeInTheDocument()
  expect(within(table).getByText('verbose')).toBeInTheDocument()
  expect(within(table).getByText('path')).toBeInTheDocument()
  expect(within(table).getByText('query')).toBeInTheDocument()

  // responses with resolved schema: enum and array are rendered
  expect(within(detail).getByText('200')).toBeInTheDocument()
  expect(within(detail).getByText('404')).toBeInTheDocument()
  expect(within(detail).getByText('The job.')).toBeInTheDocument()
  expect(within(detail).getByText(/enum: running, succeeded/)).toBeInTheDocument()
  expect(within(detail).getByText(/array of string/)).toBeInTheDocument()

  // auth
  expect(within(detail).getByText('adminToken')).toBeInTheDocument()

  // the selected operation is pressed, its sibling is not
  expect(screen.getByRole('button', { name: /GET \/api\/v1\/jobs\/\{id\}/ })).toHaveAttribute('aria-pressed', 'true')
  expect(screen.getByRole('button', { name: /POST \/api\/v1\/jobs\/\{id\}/ })).toHaveAttribute('aria-pressed', 'false')
})

test('renders a request body for a POST and marks required fields', () => {
  renderPage('/api-docs?op=createJob')
  expect(screen.getByRole('heading', { name: 'Request body' })).toBeInTheDocument()
  expect(screen.getByText('JobCreate')).toBeInTheDocument()
  const name = screen.getByText('name')
  expect(name).toHaveClass('req')
  expect(screen.getByText(/minLength: 1/)).toBeInTheDocument()
})

test('shows an honest state for an unknown operation id', () => {
  renderPage('/api-docs?op=nope')
  expect(screen.getByText(/No operation with id/)).toBeInTheDocument()
  expect(screen.getByText('nope')).toBeInTheDocument()
})

test('phone: shows the list first, opens detail with a back control, and returns', () => {
  setPhoneWidth()
  renderPage('/api-docs')
  // list only, no detail
  expect(screen.getByRole('heading', { name: 'Jobs', level: 2 })).toBeInTheDocument()
  expect(screen.queryByRole('heading', { name: 'Get a job' })).not.toBeInTheDocument()
  expect(screen.queryByRole('button', { name: /All operations/ })).not.toBeInTheDocument()

  fireEvent.click(screen.getByRole('button', { name: /GET \/api\/v1\/jobs\/\{id\}/ }))
  expect(screen.getByRole('heading', { name: 'Get a job' })).toBeInTheDocument()
  const back = screen.getByRole('button', { name: /All operations/ })
  expect(back).toBeInTheDocument()

  fireEvent.click(back)
  expect(screen.getByRole('heading', { name: 'Jobs', level: 2 })).toBeInTheDocument()
  expect(screen.queryByRole('heading', { name: 'Get a job' })).not.toBeInTheDocument()
})
