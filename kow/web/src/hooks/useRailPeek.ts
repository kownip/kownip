import { createContext, useContext } from 'react'

/** True while the rail is wide only because the pointer or focus is on it. The page reflows to make room, and
    a table uses this to keep the width it had, so the squeeze lands on its last columns (which scroll away)
    and not on its first. */
export const RailPeekContext = createContext(false)
export const useRailPeek = () => useContext(RailPeekContext)
