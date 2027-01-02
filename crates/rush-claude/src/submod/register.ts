// Refreshes a subagent's prompt cache when rush asks: a fork of the
// subagent makes one small request that reads its whole cached context,
// which starts the cache's life over. Nothing is added to the subagent's
// conversation or its parent's. rush decides which and when
// (rush_core::subkeep) and writes its asks to the file RUSH_SUBAGENT_KEEP
// names; this only does as asked, once an ask, and says why when it can't.
// rush hides the forks by their description (crates/rush-claude/src/submod.rs).
import type { EngineInterface, Register } from 'claude-code'

const MARK = 'rush cache refresh'
const PROMPT = 'Cache refresh. Use no tools. Reply with the single word ok.'
// How often the asks are read, and how long after a subagent started or a
// tool was last called: rush refreshes for up to 27 minutes.
const EVERY_MS = 5_000
const LISTEN_MS = 40 * 60_000

// How Claude Code words instruction files that differ from an earlier copy.
const CHANGED = /^(Instruction files were re-read|These instruction files changed|Instructions no longer present)/

type Ask = { n: number; agent: string; before: number }

const forks = new Set<string>()
// Forks of a subagent this process has made no request for: all it was told
// is asked about once more as theirs, and has to stand.
const whole = new Set<string>()
const taken = new Set<number>()
let starting = 0
let reading = false
let until = 0
let timer: { cancel: () => void } | undefined

async function refresh($: EngineInterface, a: Ask): Promise<string | undefined> {
  if ((await $.clock.now()) > a.before) return 'its cache would have lapsed'
  const it = (await $.agent.list()).find((x: any) => x.id === a.agent)
  if (forks.has(a.agent) || it?.description === MARK) return 'it is a refresh itself'
  // What it waits on is rush's to know: a call, or, once it has ended, a job.
  if (it?.taskStatus !== 'running' && it?.taskStatus !== 'completed') return 'it is ' + (it?.taskStatus ?? 'gone')
  starting++
  try {
    const s = await $.agent.spawn({
      prompt: PROMPT,
      description: MARK,
      subagentType: 'fork',
      parentAgentId: a.agent,
    })
    if (s.agentId === undefined) return s.deny ?? 'no fork was started'
    forks.add(s.agentId)
  } finally {
    starting--
  }
}

async function isFork($: EngineInterface, id: string): Promise<boolean> {
  if (forks.has(id)) return true
  // Its first request can go out before its spawn has answered.
  return starting > 0 && (await $.agent.list()).some((x: any) => x.id === id && x.description === MARK)
}

async function read($: EngineInterface) {
  if (reading) return
  reading = true
  try {
    const path = await $.env.get('RUSH_SUBAGENT_KEEP')
    if (!path || (await $.clock.now()) > until) {
      timer?.cancel()
      timer = undefined
      return
    }
    const text: string = await $.fs.read(path).catch(() => '')
    if (!text) return
    for (const a of JSON.parse(text) as Ask[]) {
      if (taken.has(a.n)) continue
      taken.add(a.n)
      const why = await refresh($, a).catch((err: unknown) => String(err))
      if (why !== undefined) $.ui.log(`no ${a.n} ${why}`)
    }
  } catch {
    // Half a file, or none: read again in a moment.
  } finally {
    reading = false
  }
}

async function listen($: EngineInterface) {
  until = (await $.clock.now()) + LISTEN_MS
  timer ??= $.clock.every(EVERY_MS, () => read($))
}

export const register: Register = (on) => {
  on('session.start', async ($, e, next) => {
    const r = await next(e)
    if (await $.env.get('RUSH_SUBAGENT_KEEP')) $.ui.log('ready')
    return r
  })

  on('turn.complete', async ($, e, next) => {
    const id = e.agentId
    if (id !== undefined && !forks.has(id)) await listen($)
    return next(e)
  })

  // Anyone's: a subagent may only ever run scripts, which are no tool.call.
  on('tool.call', async ($, e, next) => {
    if (forks.has(e.agentId ?? '')) return { deny: 'A cache refresh uses no tools. Reply with the single word ok.' }
    await listen($)
    return next(e)
  })

  // A compaction of the main conversation reads the instruction files
  // again, and every fork made after it is told of each that changed since
  // its subagent started: CLAUDE.md and all it imports, written to the cache
  // at every refresh, for a subagent whose own requests don't hold it.
  on('prompt.attachment', { type: 'instructions' }, async ($, e, next) => {
    const id = e.agentId
    if (id === undefined) return next(e)
    if (!CHANGED.test(e.text)) whole.add(id)
    if (whole.has(id) || !(await isFork($, id))) return next(e)
    return { text: null }
  })

  // Your own SubagentStart and SubagentStop hooks hear nothing of a refresh.
  on('classic.SubagentStart', async ($, e, next) => {
    if (forks.has(e.agent_id) || (starting > 0 && e.agent_type === 'fork')) return {}
    await listen($)
    return next(e)
  })
  on('classic.SubagentStop', async (_$, e, next) => (forks.has(e.agent_id) ? {} : next(e)))
}