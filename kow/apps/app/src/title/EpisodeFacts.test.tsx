import { expect, test } from 'vitest'
import { render, screen, within } from '@testing-library/react'
import { EpisodeFacts } from './EpisodeFacts'

const credit = (name: string, extra: object) => ({ provider: 'tmdb', provider_id: name, credit_id: name, name, original_name: name, gender: 0, known_for_department: '', popularity: 0, profile_url: '', character: '', department: '', job: '', order: 0, episode_count: 0, ...extra })

test("cast discs show moss's photo at the disc size, and the initials without one", () => {
  const episode = { id: 'e1', cast: [credit('Ana Lead', { profile_url: '/images/people/p1/profile' }), credit('Bo Plain', { order: 1 })], crew: [] }
  render(<EpisodeFacts credits={episode as never} pending={false} links={[]} />)
  const strip = screen.getByRole('region', { name: 'Cast' })
  const [ana, bo] = within(strip).getAllByRole('listitem')
  expect(ana!.querySelector('img')).toHaveAttribute('src', '/images/people/p1/profile?w=320')
  expect(bo!.querySelector('img')).toBeNull()
  expect(bo!.querySelector('.avatar-disc')).toHaveTextContent('BP')
})
