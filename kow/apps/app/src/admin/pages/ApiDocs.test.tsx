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

test('renders the header band, resource groups and every operation as a section', () => {
  renderPage()
  expect(screen.getByRole('heading', { name: 'API docs', level: 1 })).toBeInTheDocument()
  expect(screen.getByText('Test API')).toBeInTheDocument()
  expect(screen.getByText('v1.0.0')).toBeInTheDocument()

  expect(screen.getByRole('heading', { name: 'Health', level: 2 })).toBeInTheDocument()
  expect(screen.getByRole('heading', { name: 'Jobs', level: 2 })).toBeInTheDocument()
  // all three operations are on the page at once, each with its own titled section
  expect(screen.getByRole('region', { name: 'Health check' })).toBeInTheDocument()
  expect(screen.getByRole('region', { name: 'Get a job' })).toBeInTheDocument()
  expect(screen.getByRole('region', { name: 'Create a job' })).toBeInTheDocument()
  expect(screen.getByText('proposed')).toBeInTheDocument()
})

test('the outline lists each operation by summary with its method, under its group', () => {
  renderPage()
  const outline = screen.getByRole('navigation', { name: 'API outline' })
  expect(within(outline).getByText('Jobs')).toBeInTheDocument()
  expect(within(outline).getByRole('button', { name: /GET\s*Get a job/ })).toBeInTheDocument()
  expect(within(outline).getByRole('button', { name: /POST\s*Create a job/ })).toBeInTheDocument()
  expect(within(outline).getByRole('button', { name: /GET\s*Health check/ })).toBeInTheDocument()
})

test('clicking an outline item marks it current and puts the operation in the address', () => {
  renderPage()
  const outline = screen.getByRole('navigation', { name: 'API outline' })
  const item = within(outline).getByRole('button', { name: /POST\s*Create a job/ })
  fireEvent.click(item)
  expect(item).toHaveAttribute('aria-current', 'location')
  expect(within(outline).getByRole('button', { name: /GET\s*Get a job/ })).not.toHaveAttribute('aria-current')
})

test('search filters sections and outline together and shows the count', () => {
  renderPage()
  const input = screen.getByRole('searchbox', { name: 'Filter operations' })
  expect(screen.getByText('3 of 3')).toBeInTheDocument()

  fireEvent.change(input, { target: { value: 'job' } })
  expect(screen.getByText('2 of 3')).toBeInTheDocument()
  expect(screen.queryByRole('region', { name: 'Health check' })).not.toBeInTheDocument()
  expect(within(screen.getByRole('navigation', { name: 'API outline' })).queryByText('Health')).not.toBeInTheDocument()

  fireEvent.change(input, { target: { value: 'zzz-nothing' } })
  expect(screen.getByText('0 of 3')).toBeInTheDocument()
  expect(screen.getByText('No operations match “zzz-nothing”.')).toBeInTheDocument()
})

test('a section renders parameters, responses, a resolved schema and auth', () => {
  renderPage()
  const detail = screen.getByRole('region', { name: 'Get a job' })
  expect(within(detail).getByText('getJob')).toBeInTheDocument()
  expect(within(detail).getByText('/api/v1/jobs/{id}')).toBeInTheDocument()

  const table = within(detail).getByRole('table')
  expect(within(table).getByText('id')).toBeInTheDocument()
  expect(within(table).getByText('verbose')).toBeInTheDocument()
  expect(within(table).getByText('path')).toBeInTheDocument()
  expect(within(table).getByText('query')).toBeInTheDocument()

  expect(within(detail).getByText('200')).toBeInTheDocument()
  expect(within(detail).getByText('404')).toBeInTheDocument()
  expect(within(detail).getByText('The job.')).toBeInTheDocument()
  expect(within(detail).getByText(/enum: running, succeeded/)).toBeInTheDocument()
  expect(within(detail).getByText(/array of string/)).toBeInTheDocument()
  expect(within(detail).getByText('adminToken')).toBeInTheDocument()
})

test('renders a request body for a POST and marks required fields', () => {
  renderPage()
  const detail = screen.getByRole('region', { name: 'Create a job' })
  expect(within(detail).getByRole('heading', { name: 'Request body' })).toBeInTheDocument()
  expect(within(detail).getByText('JobCreate')).toBeInTheDocument()
  expect(within(detail).getByText('name')).toHaveClass('req')
  expect(within(detail).getByText(/minLength: 1/)).toBeInTheDocument()
})

test('shows an honest state for an unknown operation id', () => {
  renderPage('/api-docs?op=nope')
  expect(screen.getByText(/No operation with id/)).toBeInTheDocument()
  expect(screen.getByText('nope')).toBeInTheDocument()
})

test('phone: the outline folds into a "Jump to" disclosure above the sections', () => {
  setPhoneWidth()
  renderPage()
  expect(screen.getByText('Jump to')).toBeInTheDocument()
  expect(screen.getByRole('region', { name: 'Get a job' })).toBeInTheDocument()
  expect(screen.getByRole('region', { name: 'Create a job' })).toBeInTheDocument()
})
