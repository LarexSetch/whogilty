import { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react'
import { ApiError, type Project } from './api'

/** Loads data now, every few seconds and on `reload`. `key` tells what is loaded: a new key drops the old data. */
export function usePoll<T>(key: string, load: () => Promise<T>) {
  const [state, setState] = useState<{ key: string; data?: T; error?: ApiError | Error }>({ key })
  const latest = useRef(load)
  latest.current = load
  const turn = useRef(0)

  const reload = useCallback(async () => {
    // Only the newest request may change the state.
    const mine = ++turn.current
    try {
      const data = await latest.current()
      if (mine === turn.current) setState({ key, data })
    } catch (e) {
      if (mine === turn.current) setState((old) => ({ ...(old.key === key ? old : { key }), error: e as Error }))
    }
  }, [key])

  useEffect(() => {
    void reload()
    const timer = setInterval(() => {
      if (!document.hidden) void reload()
    }, 3000)
    return () => {
      clearInterval(timer)
      turn.current++
    }
  }, [reload])

  const current = state.key === key ? state : { key }
  return { data: current.data, error: current.error, reload }
}

/** Runs a change, then refreshes the page data. Resolves to false after showing the error if it failed. */
export type Act = (change: () => Promise<unknown>) => Promise<boolean>
export const ActContext = createContext<Act>(async () => false)
export const useAct = () => useContext(ActContext)

/** The project the pages show. Addresses start with its id: `#/1`, `#/1/task/4`, `#/1/runner`, `#/1/projects`. */
export const ProjectContext = createContext<Project>({ id: 0, name: '', archived: false })
export const useProject = () => useContext(ProjectContext)

export function useHash() {
  const [hash, setHash] = useState(location.hash)
  useEffect(() => {
    const update = () => setHash(location.hash)
    addEventListener('hashchange', update)
    return () => removeEventListener('hashchange', update)
  }, [])
  return hash.replace(/^#\/?/, '').split('/')
}

export const time = (seconds: number) =>
  new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })
