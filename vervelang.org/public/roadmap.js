// Ordered by milestone. Set state to "complete", "active" or "planned".
// Add evidence as [link label, public URL] when results are published.
export const milestones = [
  {
    id: 'M1',
    title: 'Proof feasibility',
    state: 'complete',
    summary:
      'We tested two ways to represent the withdrawal rule. For each, an independent checker validated all 9 proofs and we replayed all 14 counterexamples.',
    goal: 'We chose linear integer arithmetic with explicit range checks. The proofs totaled 127 KB, compared with about 36 MB for bit-vectors.',
    evidence: [
      'Read the M1 results',
      'https://github.com/jtwebman/verve/blob/main/m1/RESULTS.md',
    ],
  },
  {
    id: 'M2',
    title: 'The language core',
    state: 'active',
    summary:
      'In M1 we wrote the proof obligations by hand. Now we’re building the compiler that generates them from Verve programs, alongside an interpreter that can replay a failing example.',
    goal: 'Verify the examples in the language card, explain a broken program with a concrete input and reject a proof that belongs to another program.',
    evidence: [
      'Explore the language card',
      'https://github.com/jtwebman/verve/blob/main/docs/card.md',
    ],
  },
  {
    id: 'M3',
    title: 'English to verified code',
    state: 'planned',
    summary:
      'Ask a fresh AI model to implement an unfamiliar rule and handle a change without losing existing guarantees.',
    goal: 'Run the withdrawal demo, catch all seven deliberately broken implementations and block an unapproved change to the contract.',
  },
  {
    id: 'M4',
    title: 'Local history and parallel drafts',
    state: 'planned',
    summary:
      'Store functions, contracts, intent and proof certificates in a local graph. Let several agents work in one directory.',
    goal: 'Combine independent drafts, catch conflicting edits and replay stored proofs offline after a restart.',
  },
  {
    id: 'M5',
    title: 'Three compilation targets',
    state: 'planned',
    summary:
      'Compile the same program to WebAssembly, x86-64 and ARM64. Bundle each build with its contracts and certificates.',
    goal: 'Compare every target with the interpreter on examples, edge cases and generated inputs. Replay the proofs on a fresh machine.',
  },
  {
    id: 'M6',
    title: 'Memory, loops and strings',
    state: 'planned',
    summary:
      'Add data structures, loops, ownership, borrowing and slices while keeping operations precisely defined.',
    goal: 'Verify loop termination, memory bounds, borrowing rules and UTF-8 validity.',
  },
  {
    id: 'M7',
    title: 'Effects and concurrency',
    state: 'planned',
    summary:
      'Connect programs to external libraries and concurrent processes. Make every assumption about outside code visible.',
    goal: 'Enforce declared effects, report foreign contracts and reproduce a failure from recorded inputs and scheduling decisions.',
  },
  {
    id: 'M8',
    title: 'Safety limits and runtime explanations',
    state: 'planned',
    summary:
      'Trace runtime decisions back to the original request and account for sensitive information and resource use.',
    goal: 'Check data flows and resource bounds, then explain a recorded event using the rule that caused it.',
  },
]
