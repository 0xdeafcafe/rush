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
// How often the asks are read, and how long after the session began or a
// subagent last did something: rush refreshes for up to 30 minutes.
const EVERY_MS = 5_000
const LISTEN_MS = 40 * 60_000

type Ask = { n: number; agent: string; waiting: boolean; before: number }

const forks = new Set<string>()
// Each subagent's calls under way: with none, it is making a request.
const calls = new Map<string, number>()
const taken = new Set<number>()
let starting = 0
let reading = false
let until = 0
let timer: { cancel: () => void } | undefined

async function refresh($: EngineInterface, a: Ask): Promise<string | undefined> {
  if ((await $.clock.now()) > a.before) return 'its cache would have lapsed'
  const it = (await $.agent.list()).find((x: any) => x.id === a.agent)
  if (forks.has(a.agent) || it?.description === MARK) return 'it is a refresh itself'
  if (a.waiting) {
    if (it?.taskStatus !== 'running' || !calls.get(a.agent)) return 'it waits on no call'
  } else if (it !== undefined && it.taskStatus !== 'completed') {
    return 'it is ' + it.taskStatus
  }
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
    if (await $.env.get('RUSH_SUBAGENT_KEEP')) {
      // One resumed may be asked for a subagent that ended before.
      await listen($)
      $.ui.log('ready')
    }
    return r
  })

  on('turn.complete', async ($, e, next) => {
    const id = e.agentId
    if (id !== undefined && !forks.has(id)) await listen($)
    return next(e)
  })

  on('tool.call', async ($, e, next) => {
    const id = e.agentId
    if (id === undefined) return next(e)
    if (forks.has(id)) return { deny: 'A cache refresh uses no tools. Reply with the single word ok.' }
    if (timer === undefined) await listen($)
    calls.set(id, (calls.get(id) ?? 0) + 1)
    try {
      return await next(e)
    } finally {
      const n = (calls.get(id) ?? 1) - 1
      if (n > 0) calls.set(id, n)
      else calls.delete(id)
    }
  })

  // Your own SubagentStart and SubagentStop hooks hear nothing of a refresh.
  on('classic.SubagentStart', async (_$, e, next) =>
    forks.has(e.agent_id) || (starting > 0 && e.agent_type === 'fork') ? {} : next(e),
  )
  on('classic.SubagentStop', async (_$, e, next) => (forks.has(e.agent_id) ? {} : next(e)))
}