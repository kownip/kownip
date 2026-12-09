import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'
import { LOG_LINE_CAP } from '../api/queries/logStream'

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const error = (status: number, code = 'internal') => json({ error: { code, message: 'private server detail' } }, status)
type Handler = () => Response | Promise<Response>
function serve(routes: Record<string, Handler>) {
  const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
    const path = String(url)
    const handler = routes[`${init?.method ?? 'GET'} ${path}`]
    if (handler) return await handler()
    if (path.startsWith('/api/v1/admin/queue/logs/stream')) return error(403, 'forbidden')
    return error(404, 'not_found')
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}
function renderPage(path: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } })
  return render(<QueryClientProvider client={client}><MemoryRouter initialEntries={[adminPath(path)]}><PagesMount /></MemoryRouter></QueryClientProvider>)
}
const task = { id: 't1', job_id: 'j1', label: 'Probe film', kind: 'probe', key: 'film', state: 'failed', priority: 'requested', aged: true, attempts: 2, max_attempts: 3, created_at: '2026-01-01T00:00:00Z', last_error: 'probe failed' }
const queue = { lanes: [{ name: 'workers', used: 1, capacity: 4 }], pending: { idle: 0, background: 2, normal: 0, requested: 3 }, running: 1, running_tasks: [{ id: 't1', kind: 'probe', key: 'film' }] }
beforeEach(() => localStorage.clear())
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

function endedStream(message: string) {
  const events = `event: log\nid: 1\ndata: ${JSON.stringify({ seq: 1, time: '2026-01-01T00:00:00Z', level: 'info', message })}\n\nevent: end\ndata: {"state":"completed"}\n\n`
  return new Response(new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(new TextEncoder().encode(events))
      controller.close()
    },
  }), { headers: { 'Content-Type': 'text/event-stream' } })
}

function controlledStream() {
  let controller!: ReadableStreamDefaultController<Uint8Array>
  const response = new Response(new ReadableStream<Uint8Array>({ start(value) { controller = value } }), { headers: { 'Content-Type': 'text/event-stream' } })
  return {
    response,
    send(messages: string[]) {
      controller.enqueue(new TextEncoder().encode(messages.map(message =>
        `event: log\ndata: ${JSON.stringify({ time: '2026-01-01T00:00:00Z', level: 'info', message })}\n\n`,
      ).join('')))
    },
    close() { controller.close() },
  }
}

test('clear at the log cap hides old lines and still shows later events', async () => {
  const stream = controlledStream()
  serve({ 'GET /api/v1/admin/queue': () => json(queue), 'GET /api/v1/admin/queue/logs/stream': () => stream.response })
  renderPage('/queue')
  try {
    const logs = await screen.findByRole('region', { name: 'Live task log' })
    expect(await within(logs).findByText('Live')).toBeInTheDocument()
    stream.send(Array.from({ length: LOG_LINE_CAP }, (_, n) => `old line ${n}`))
    await waitFor(() => expect(within(logs).getAllByRole('listitem')).toHaveLength(LOG_LINE_CAP))
    fireEvent.click(within(logs).getByRole('button', { name: 'Clear' }))
    expect(within(logs).queryByRole('list', { name: 'Live log' })).toBeNull()
    stream.send(['first after clear'])
    expect(await within(logs).findByText('first after clear')).toBeInTheDocument()
    expect(within(logs).getAllByRole('listitem')).toHaveLength(1)
    stream.send(['second after clear'])
    expect(await within(logs).findByText('second after clear')).toBeInTheDocument()
    expect(within(logs).getAllByRole('listitem')).toHaveLength(2)
  } finally { cleanup(); stream.close() }
})

test('selecting another log target resets the clear watermark', async () => {
  const all = controlledStream()
  const selected = controlledStream()
  serve({
    'GET /api/v1/admin/queue': () => json(queue),
    'GET /api/v1/admin/queue/logs/stream': () => all.response,
    'GET /api/v1/admin/queue/logs/stream?task=t1': () => selected.response,
  })
  renderPage('/queue')
  try {
    const logs = await screen.findByRole('region', { name: 'Live task log' })
    expect(await within(logs).findByText('Live')).toBeInTheDocument()
    all.send(['all first', 'all second'])
    expect(await within(logs).findByText('all second')).toBeInTheDocument()
    fireEvent.click(within(logs).getByRole('button', { name: 'Clear' }))
    const running = await screen.findByRole('region', { name: 'Running now' })
    fireEvent.click(within(running).getByRole('button', { name: 'Task log for probe film' }))
    await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([url]) => String(url) === '/api/v1/admin/queue/logs/stream?task=t1')).toBe(true))
    selected.send(['selected first'])
    const nextLogs = screen.getByRole('region', { name: 'Live task log' })
    expect(await within(nextLogs).findByText('selected first')).toBeInTheDocument()
    expect(within(nextLogs).getAllByRole('listitem')).toHaveLength(1)
  } finally { cleanup(); all.close(); selected.close() }
})

test('queue selects task, job and all logs and closes the previous stream', async () => {
  const base = '/api/v1/admin/queue/logs/stream'
  const taskID = 'task/one'
  const jobID = 'job one'
  const taskPath = `${base}?${new URLSearchParams({ task: taskID })}`
  const jobPath = `${base}?${new URLSearchParams({ job: jobID })}`
  const fetchMock = serve({
    'GET /api/v1/admin/queue': () => json({ ...queue, running_tasks: [{ id: taskID, job_id: jobID, kind: 'probe', key: 'film' }] }),
    [`GET ${base}`]: () => endedStream('all tasks line'),
    [`GET ${taskPath}`]: () => endedStream('selected task line'),
    [`GET ${jobPath}`]: () => endedStream('selected job line'),
  })
  renderPage('/queue')
  expect(await screen.findByText('all tasks line')).toBeInTheDocument()
  const running = await screen.findByRole('region', { name: 'Running now' })
  const taskLog = within(running).getByRole('button', { name: 'Task log for probe film' })
  const jobLog = within(running).getByRole('button', { name: 'Job log for probe film' })
  expect(within(screen.getByRole('region', { name: 'Live task log' })).getByText('All running tasks')).toBeInTheDocument()
  fireEvent.click(taskLog)
  expect(taskLog).toHaveAttribute('aria-pressed', 'true')
  expect(within(screen.getByRole('region', { name: 'Live task log' })).getByText('probe · film')).toBeInTheDocument()
  expect(await screen.findByText('selected task line')).toBeInTheDocument()
  expect(screen.queryByText('all tasks line')).toBeNull()
  fireEvent.click(jobLog)
  expect(taskLog).toHaveAttribute('aria-pressed', 'false')
  expect(jobLog).toHaveAttribute('aria-pressed', 'true')
  expect(within(screen.getByRole('region', { name: 'Live task log' })).getByText('Job for probe · film')).toBeInTheDocument()
  expect(await screen.findByText('selected job line')).toBeInTheDocument()
  expect(screen.queryByText('selected task line')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Show all task logs' }))
  expect(jobLog).toHaveAttribute('aria-pressed', 'false')
  expect(await screen.findByText('all tasks line')).toBeInTheDocument()
  const calls = fetchMock.mock.calls.filter(([url]) => String(url).startsWith(base))
  expect(calls.map(([url]) => url)).toEqual([base, taskPath, jobPath, base])
  for (const [, init] of calls.slice(0, -1)) expect(init?.signal?.aborted).toBe(true)
})

test('queue reconnects after a transient stream error', async () => {
  let attempts = 0
  serve({
    'GET /api/v1/admin/queue': () => json(queue),
    'GET /api/v1/admin/queue/logs/stream': () => ++attempts === 1 ? error(503) : endedStream('reconnected line'),
  })
  renderPage('/queue')
  expect(await screen.findByText('Reconnecting…')).toBeInTheDocument()
  expect(await screen.findByText('reconnected line', {}, { timeout: 3000 })).toBeInTheDocument()
  expect(attempts).toBe(2)
})

test('queue shows worker slots, priority counts and linked running tasks', async () => {
  const fetchMock = serve({
    'GET /api/v1/admin/queue': () => json({ ...queue, lanes: [...queue.lanes, { name: 'disk', used: 1, capacity: 1 }] }),
  })
  renderPage('/queue')
  const workers = await screen.findByRole('region', { name: 'Workers' })
  expect(workers).toHaveTextContent('1 / 4 busy')
  expect(workers).toHaveTextContent('3 slots available')
  expect(workers.querySelectorAll('.worker-capacity-track > span')).toHaveLength(4)
  expect(workers.querySelectorAll('.worker-capacity-track > [data-busy]')).toHaveLength(1)
  expect(screen.getByRole('region', { name: 'Shared limits' })).toHaveTextContent('1 / 1 · At limit')
  expect(screen.getByRole('region', { name: 'Running now' })).toHaveTextContent('1 task')
  const waiting = screen.getByRole('region', { name: 'Waiting by priority' })
  expect(waiting).toHaveTextContent('5 tasks')
  expect(within(waiting).getByText('Requested').nextSibling).toHaveTextContent('3')
  expect(within(waiting).getByText('Background').nextSibling).toHaveTextContent('2')
  expect(screen.getByRole('link', { name: 'Details for probe film' })).toHaveAttribute('href', '/admin/tasks/t1')
  await waitFor(() => expect(fetchMock.mock.calls.some(([url]) => url === '/api/v1/admin/queue/logs/stream')).toBe(true))
})

test('queue load failure can recover to its empty state', async () => {
  let failing = true
  serve({ 'GET /api/v1/admin/queue': () => failing ? error(500) : json({ lanes: [], pending: {}, running: 0, running_tasks: [] }) })
  renderPage('/queue')
  const alert = await screen.findByRole('alert')
  expect(alert).toHaveTextContent("Couldn't refresh the queue.")
  failing = false
  fireEvent.click(within(alert).getByRole('button', { name: 'Retry' }))
  expect(await screen.findByText('kownip reported no worker slots.')).toBeInTheDocument()
  expect(screen.getByText('No tasks are running.')).toBeInTheDocument()
})

test('task shows details, parent job and a task-filtered log', async () => {
  const fetchMock = serve({ 'GET /api/v1/tasks/t1': () => json(task) })
  renderPage('/tasks/t1')
  expect(await screen.findByRole('heading', { name: 'Probe film', level: 1 })).toBeInTheDocument()
  const details = screen.getByRole('region', { name: 'Details' })
  expect(within(details).getByText('requested (aged)')).toBeInTheDocument()
  expect(within(details).getByText('probe failed')).toBeInTheDocument()
  expect(document.querySelector('.crumb')).toHaveAttribute('href', '/admin/jobs/j1')
  await waitFor(() => expect(fetchMock.mock.calls.some(([url]) => url === '/api/v1/admin/queue/logs/stream?task=t1')).toBe(true))
})

test('missing task is distinct from a failed load and never opens its log', async () => {
  const fetchMock = serve({ 'GET /api/v1/tasks/t1': () => error(404, 'not_found') })
  renderPage('/tasks/t1')
  expect(await screen.findByText('Task not found. Completed tasks may no longer be stored.')).toBeInTheDocument()
  expect(screen.queryByRole('alert')).toBeNull()
  expect(fetchMock.mock.calls.some(([url]) => String(url).includes('/logs/stream'))).toBe(false)
})

test.each([403, 500])('task load %i is a retryable error, not missing', async status => {
  let failing = true
  serve({ 'GET /api/v1/tasks/t1': () => failing ? error(status) : json(task) })
  renderPage('/tasks/t1')
  const alert = await screen.findByRole('alert')
  expect(alert).toHaveTextContent("Couldn't load the task")
  failing = false
  fireEvent.click(within(alert).getByRole('button', { name: 'Retry' }))
  expect(await screen.findByRole('heading', { name: 'Probe film' })).toBeInTheDocument()
})

test('retry disables while posting and refreshes the task after success', async () => {
  let current = task
  let finish!: (response: Response) => void
  const fetchMock = serve({
    'GET /api/v1/tasks/t1': () => json(current),
    'POST /api/v1/tasks/t1/retry': () => new Promise<Response>(resolve => { finish = resolve }),
  })
  renderPage('/tasks/t1')
  const button = await screen.findByRole('button', { name: 'Retry task' })
  fireEvent.click(button)
  await waitFor(() => expect(button).toBeDisabled())
  await waitFor(() => expect(finish).toBeTypeOf('function'))
  current = { ...task, state: 'pending', attempts: 0 }
  finish(json(current))
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Retry task' })).toBeNull())
  expect(within(screen.getByRole('region', { name: 'Details' })).getByText('pending')).toBeInTheDocument()
  expect(fetchMock.mock.calls.filter(([, init]) => init?.method === 'POST').map(([url]) => url)).toEqual(['/api/v1/tasks/t1/retry'])
})

test.each([403, 409])('retry refusal %i preserves the failed task', async status => {
  serve({ 'GET /api/v1/tasks/t1': () => json(task), 'POST /api/v1/tasks/t1/retry': () => error(status, status === 403 ? 'forbidden' : 'not_failed') })
  renderPage('/tasks/t1')
  fireEvent.click(await screen.findByRole('button', { name: 'Retry task' }))
  await waitFor(() => expect(screen.getByRole('button', { name: 'Retry task' })).toBeEnabled())
  expect(screen.queryByText('Task queued again.')).toBeNull()
  expect(within(screen.getByRole('region', { name: 'Details' })).getByText('failed')).toBeInTheDocument()
})
