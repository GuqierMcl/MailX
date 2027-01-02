import { useState } from 'react'
import type { Topic } from './tour-state'
import { CleanupPractice } from './practice-cleanup'
import { Practice } from './practice'

type Props = { topic: Topic; close: () => void; leave: (menu: boolean) => void }

// Remount the example on restart. Nothing here receives the mailbox or the client.
export function PracticeTour(props: Props) {
  const [round, setRound] = useState(0)
  const Exercise = props.topic === 'cleanup' ? CleanupPractice : Practice
  return <Exercise key={round} {...props} restart={() => setRound(n => n + 1)} />
}

export type ExerciseProps = Props & { restart: () => void }
