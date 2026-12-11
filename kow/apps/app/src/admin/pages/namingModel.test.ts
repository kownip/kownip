import { expect, test } from 'vitest'
import { ApiError } from '@kow/shared'
import { problemsFrom } from './namingModel'


test('invalid_naming puts each message under its field; an unknown field goes to the form', () => {
  const error = new ApiError(400, 'invalid_naming', 'invalid naming', {
    violations: [
      { field: 'standard_episode', message: 'Must contain season and episode numbers OR Original Title' },
      { field: 'standard_episode', message: 'Second.' },
      { field: 'colon', message: 'Bad colon.' },
      { field: 'something_new', message: 'Odd.' },
    ],
  })
  const p = problemsFrom(error)
  expect(p.fields.standard_episode).toBe('Must contain season and episode numbers OR Original Title Second.')
  expect(p.fields.colon).toBe('Bad colon.')
  expect(p.form).toBe('Odd.')
})

