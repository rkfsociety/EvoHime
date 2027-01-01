// @vitest-environment jsdom
import { cleanup, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it } from 'vitest'

import {
  activeAgentsForProject,
  activeHoneycombDispatches,
  applyHoneycombDelta,
  findHoneycombProjectCity,
  HONEYCOMB_SECTOR_CAPACITY,
  parseHoneycombWorldDelta,
  selectHoneycombCityWorld,
  syncLiveHiveWorld
} from '../src/shared/hive-city-map'
import { StudioApp } from '../src/renderer/src/hive-studio-app'
import { buildHoneycombStudioWorld, STUDIO_ACTIVE_AGENT_PROJECTION_LIMIT, STUDIO_PROJECT_PARALLEL_CEILING } from '../src/renderer/src/hive-studio-simulation'
import { groupModulesIntoClusters } from '../src/renderer/src/components/hive/pulse-layout'

describe('buildHoneycombStudioWorld (пульсы)', () => {
  it('starts with only a single Queen citadel in zero stage', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'zero',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 5,
      remodelSeed: 0
    })

    expect(world.cities).toHaveLength(1)
    expect(world.cities[0]?.hasQueenCitadel).toBe(true)
    expect(world.cities[0]?.sectors).toHaveLength(0)
    expect(world.cities[0]?.modules).toHaveLength(0)
    expect(world.activeDispatches).toHaveLength(0)
  })

  it('enforces 3 homogeneous-role agents per sector on ring 1 and connects multiple cities via outer rings', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 3,
      agentCount: 7,
      remodelSeed: 0
    })

    const primary = world.cities[0]!
    const agents = primary.sectors.flatMap((sector) => sector.agents)
    expect(activeHoneycombDispatches(world, agents)).toHaveLength(7)
    expect(primary.sectors.length).toBe(4)
    for (const sector of primary.sectors) {
      expect(sector.agents.length).toBeGreaterThan(0)
      expect(sector.agents.length).toBeLessThanOrEqual(HONEYCOMB_SECTOR_CAPACITY)
      for (const agent of sector.agents) {
        expect(agent.role).toBe(sector.role)
      }
    }

    expect(world.cities).toHaveLength(3)
    expect(world.cities.filter((c) => c.hasQueenCitadel)).toHaveLength(3)
    expect(world.intercityLinks).toHaveLength(0)

    // Города-сателлиты разнесены достаточно далеко друг от друга и от Королевы.
    for (let i = 0; i < world.cities.length; i += 1) {
      for (let j = i + 1; j < world.cities.length; j += 1) {
        const a = world.cities[i]!
        const b = world.cities[j]!
        const dist = Math.hypot(b.worldCenterX - a.worldCenterX, b.worldCenterY - a.worldCenterY)
        expect(dist).toBeGreaterThan(400)
      }
    }

    // При большом количестве агентов (15) названия секторов остаются уникальными.
    const crowded = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 15,
      remodelSeed: 0
    })
    const crowdedLabels = crowded.cities[0]!.sectors.map((s) => s.label)
    expect(new Set(crowdedLabels).size).toBe(crowdedLabels.length)
    for (const label of crowdedLabels) {
      expect(label).not.toMatch(/#\d+/)
    }
  })

  it('creates 48 distinct rendered project-sector groups without inventing workers or trips', () => {
    const options = {
      scenario: 'many-sectors' as const,
      stage: 'pipeline' as const,
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 2,
      agentCount: 1,
      remodelSeed: 0
    }
    const world = buildHoneycombStudioWorld(options)
    const primary = world.cities[0]!
    const groups = groupModulesIntoClusters(primary)
    expect(primary.modules).toHaveLength(48)
    expect(groups).toHaveLength(48)
    expect(new Set(groups.map(group => group.id)).size).toBe(48)
    expect(new Set(groups.map(group => group.label)).size).toBe(48)
    expect(primary.sectors.flatMap(sector => sector.agents)).toHaveLength(1)
    expect(world.activeDispatches).toHaveLength(1)
    expect(world.cities[1]!.sectors).toHaveLength(0)
    expect(buildHoneycombStudioWorld({ ...options, stage: 'zero' }).cities[0]!.modules).toHaveLength(0)
  })

  it('uses the actual 64-record projection ceiling without creating 256 visible agent records', () => {
    const world = buildHoneycombStudioWorld({
      scenario: 'max-projection', stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 2, agentCount: STUDIO_ACTIVE_AGENT_PROJECTION_LIMIT, remodelSeed: 0
    })
    const agents = world.cities[0]!.sectors.flatMap(sector => sector.agents)
    expect(agents).toHaveLength(64)
    expect(new Set(agents.map(agent => agent.id)).size).toBe(64)
    expect(world.cities[0]!.sectors).toHaveLength(24)
    expect(STUDIO_PROJECT_PARALLEL_CEILING).toBe(256)
    expect(world.activeDispatches).toHaveLength(64)
  })

  it('falls back primary citadel to the first added project when Eva sources are not configured', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'scouting',
      paused: false,
      primaryProjectConfigured: false,
      projectCount: 2,
      agentCount: 2,
      remodelSeed: 0
    })

    expect(world.cities[0]?.projectName).toBe('CodexGUI')
    expect(world.cities[0]?.hasQueenCitadel).toBe(true)
    expect(world.cities[1]?.hasQueenCitadel).toBe(true)
  })

  it('clears all active pulses when paused', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: true,
      primaryProjectConfigured: true,
      projectCount: 2,
      agentCount: 6,
      remodelSeed: 0
    })

    expect(world.paused).toBe(true)
    expect(world.activeDispatches).toHaveLength(0)
  })

  it('applies incremental HoneycombWorldDelta events cleanly', () => {
    const base = buildHoneycombStudioWorld({
      stage: 'zero',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 0,
      remodelSeed: 0
    })
    const delta = parseHoneycombWorldDelta({
      schemaVersion: 3,
      fromRevision: base.revision,
      toRevision: base.revision + 1,
      requiresFullResync: false,
      events: [
        {
          type: 'sector.create',
          cityId: 'city-primary',
          sector: {
            id: 'city-primary:sector:0',
            cityId: 'city-primary',
            coord: { q: 0, r: 1 },
            ring: 1,
            label: 'Исполнители',
            role: 'executor',
            capacity: 3,
            agents: []
          }
        },
        {
          type: 'agent.spawn',
          cityId: 'city-primary',
          sectorId: 'city-primary:sector:0',
          agent: {
            id: 'agent-1',
            name: 'Агент #1',
            role: 'executor',
            sectorId: 'city-primary:sector:0',
            topic: 'разведка',
            busy: true,
            activeTripId: 'trip-1'
          }
        }
      ]
    })
    expect(delta).not.toBeNull()
    const next = applyHoneycombDelta(base, delta!)
    expect(next.revision).toBe(base.revision + 1)
    expect(next.cities[0]?.sectors).toHaveLength(1)
    expect(next.cities[0]?.sectors[0]?.agents).toHaveLength(1)
  })

  it('unpauses paused world when delta brings pulse.dispatch or paused=false', () => {
    const base = buildHoneycombStudioWorld({
      stage: 'zero',
      paused: true,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 0,
      remodelSeed: 0
    })
    expect(base.paused).toBe(true)

    const delta = parseHoneycombWorldDelta({
      schemaVersion: 3,
      fromRevision: base.revision,
      toRevision: base.revision + 1,
      requiresFullResync: false,
      events: [
        {
          type: 'pulse.dispatch',
          dispatch: {
            id: 'trip-1',
            cityId: base.primaryCityId,
            agentId: 'agent-1',
            role: 'executor',
            pulseKind: 'task',
            fromNodeId: `${base.primaryCityId}:citadel`,
            toNodeId: `${base.primaryCityId}:sector:0`,
            startedAtMs: 1_700_000_000_000
          }
        }
      ]
    })
    expect(delta).not.toBeNull()
    const next = applyHoneycombDelta(base, delta!)
    expect(next.paused).toBe(false)
    expect(next.queenWorking).toBe(true)
    expect(next.activeDispatches).toHaveLength(1)

    const pausedAgain = applyHoneycombDelta(next, {
      schemaVersion: 3,
      fromRevision: next.revision,
      toRevision: next.revision + 1,
      requiresFullResync: false,
      paused: true,
      queenWorking: false,
      events: []
    })
    expect(pausedAgain.paused).toBe(true)
    expect(pausedAgain.queenWorking).toBe(false)
    expect(pausedAgain.activeDispatches).toHaveLength(0)
  })

  it('removes a finished one-shot pulse on pulse.arrived delta', () => {
    const base = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 1,
      remodelSeed: 0
    })
    const dispatch = {
      id: 'file-77',
      cityId: base.primaryCityId,
      agentId: 'agent-1',
      role: 'executor' as const,
      pulseKind: 'file_access' as const,
      fromNodeId: `${base.primaryCityId}:sector:0`,
      toNodeId: `${base.primaryCityId}:citadel`,
      startedAtMs: 1_700_000_000_000
    }
    const dispatchDelta = parseHoneycombWorldDelta({
      schemaVersion: 3,
      fromRevision: base.revision,
      toRevision: base.revision + 1,
      requiresFullResync: false,
      events: [{ type: 'pulse.dispatch', dispatch }]
    })
    expect(dispatchDelta).not.toBeNull()
    const withPulse = applyHoneycombDelta(base, dispatchDelta!)
    expect(withPulse.activeDispatches).toHaveLength(2)

    const arrivedDelta = parseHoneycombWorldDelta({
      schemaVersion: 3,
      fromRevision: withPulse.revision,
      toRevision: withPulse.revision + 1,
      requiresFullResync: false,
      events: [{ type: 'pulse.arrived', dispatchId: 'file-77' }]
    })
    expect(arrivedDelta).not.toBeNull()
    const afterArrival = applyHoneycombDelta(withPulse, arrivedDelta!)
    expect(afterArrival.activeDispatches).toHaveLength(1)
    expect(
      afterArrival.activeDispatches.some((d) => d.id === 'file-77')
    ).toBe(false)
  })

  it('syncs agent activeTripId on pulse.dispatch so file_access dispatches stay visible', () => {
    const base = buildHoneycombStudioWorld({
      stage: 'zero',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 0,
      remodelSeed: 0
    })

    const spawnDelta = parseHoneycombWorldDelta({
      schemaVersion: 3,
      fromRevision: base.revision,
      toRevision: base.revision + 1,
      requiresFullResync: false,
      events: [
        {
          type: 'sector.create',
          cityId: base.primaryCityId,
          sector: {
            id: 'sector-2',
            cityId: base.primaryCityId,
            coord: { q: 1, r: 0 },
            ring: 1,
            label: 'Исполнение',
            role: 'executor',
            capacity: HONEYCOMB_SECTOR_CAPACITY,
            agents: []
          }
        },
        {
          type: 'agent.spawn',
          cityId: base.primaryCityId,
          sectorId: 'sector-2',
          agent: {
            id: 'agent-30',
            name: 'Агент agent-30',
            role: 'executor',
            sectorId: 'sector-2',
            topic: 'Исследователь архитектуры',
            busy: true,
            activeTripId: null
          }
        }
      ]
    })
    expect(spawnDelta).not.toBeNull()
    const spawned = applyHoneycombDelta(base, spawnDelta!)

    const fileDelta = parseHoneycombWorldDelta({
      schemaVersion: 3,
      fromRevision: spawned.revision,
      toRevision: spawned.revision + 1,
      requiresFullResync: false,
      events: [
        {
          type: 'pulse.dispatch',
          dispatch: {
            id: 'file-32',
            cityId: base.primaryCityId,
            agentId: 'agent-30',
            role: 'executor',
            pulseKind: 'file_access',
            fromNodeId: 'sector-2',
            toNodeId: `${base.primaryCityId}:mod:docs`,
            filePath: 'docs/architecture.md',
            accessKind: 'read',
            startedAtMs: 1_700_000_001_000
          }
        }
      ]
    })
    expect(fileDelta).not.toBeNull()
    const reading = applyHoneycombDelta(spawned, fileDelta!)

    const agentWhileReading = reading.cities[0]?.sectors[0]?.agents[0]
    expect(agentWhileReading?.busy).toBe(true)
    expect(agentWhileReading?.activeTripId).toBe('file-32')

    const visibleDispatches = activeHoneycombDispatches(reading, [{ role: 'executor' }])
    expect(visibleDispatches).toHaveLength(1)
    expect(visibleDispatches[0]?.id).toBe('file-32')
    expect(visibleDispatches[0]?.pulseKind).toBe('file_access')

    const liveReading = syncLiveHiveWorld(
      reading,
      [{ displayName: 'Исследователь архитектуры', role: 'executor', currentAction: 'reading' }],
      { paused: false, queenWorking: true }
    )
    expect(liveReading.activeDispatches.map((dispatch) => dispatch.id)).toEqual(['file-32'])

    // The scoped daemon uses the actual task ID as its node ID. A changed
    // display label cannot suppress that real dispatch.
    const renamed = syncLiveHiveWorld(
      reading,
      [{ id: agentWhileReading!.id, displayName: 'Новое имя из снимка', role: 'executor', currentAction: 'reading' }],
      { paused: false, queenWorking: true }
    )
    expect(renamed.activeDispatches.map((dispatch) => dispatch.id)).toEqual(['file-32'])

    // The separate task snapshot may already show completed while the daemon
    // still has a real same-city return in flight; never manufacture one from
    // a task status alone, and do not retain it after the backend arrival.
    const file = reading.activeDispatches[0]!
    const returnWorld = {
      ...reading,
      activeDispatches: [{
        ...file,
        pulseKind: 'report' as const,
        fromNodeId: agentWhileReading!.sectorId,
        toNodeId: `${reading.primaryCityId}:citadel`
      }]
    }
    const returning = syncLiveHiveWorld(returnWorld, [], { paused: false, queenWorking: false })
    expect(returning.activeDispatches.map((dispatch) => dispatch.id)).toEqual(['file-32'])
    const wrongCity = {
      ...returnWorld,
      activeDispatches: returnWorld.activeDispatches.map((dispatch) => ({ ...dispatch, cityId: 'other-city' }))
    }
    expect(syncLiveHiveWorld(wrongCity, [], { paused: false, queenWorking: false }).activeDispatches).toHaveLength(0)
    expect(syncLiveHiveWorld({ ...returnWorld, activeDispatches: [] }, [], { paused: false, queenWorking: false }).activeDispatches).toHaveLength(0)
    expect(syncLiveHiveWorld(returnWorld, [], { paused: true, queenWorking: false }).activeDispatches).toHaveLength(0)

    // Even an exact matching return cannot legitimize another backend row
    // with the same trip identifier and conflicting endpoints or kind.
    const realReturn = returnWorld.activeDispatches[0]!
    for (const conflicting of [
      { ...realReturn, toNodeId: 'unrelated-module' },
      { ...realReturn, pulseKind: 'file_access' as const },
      { ...realReturn, cityId: 'other-city' }
    ]) {
      const duplicate = { ...returnWorld, activeDispatches: [realReturn, conflicting] }
      expect(activeHoneycombDispatches(duplicate, [{ id: realReturn.agentId, role: realReturn.role }])).toHaveLength(0)
      expect(syncLiveHiveWorld(duplicate, [], { paused: false, queenWorking: false }).activeDispatches).toHaveLength(0)
    }
    const wrongRole = { ...returnWorld, activeDispatches: [{ ...realReturn, role: 'reviewer' }] }
    expect(activeHoneycombDispatches(wrongRole, [])).toHaveLength(0)
    expect(activeHoneycombDispatches({ ...returnWorld, paused: true }, [])).toHaveLength(0)

    const arrivedDelta = parseHoneycombWorldDelta({
      schemaVersion: 3,
      fromRevision: reading.revision,
      toRevision: reading.revision + 1,
      requiresFullResync: false,
      events: [{ type: 'pulse.arrived', dispatchId: 'file-32' }]
    })
    expect(arrivedDelta).not.toBeNull()
    const finished = applyHoneycombDelta(reading, arrivedDelta!)
    const agentAfter = finished.cities[0]?.sectors[0]?.agents[0]
    expect(agentAfter?.activeTripId).toBeNull()
    expect(activeHoneycombDispatches(finished, [{ role: 'executor' }])).toHaveLength(0)

    const liveSynced = syncLiveHiveWorld(
      finished,
      [{ displayName: 'Исследователь архитектуры', role: 'executor', currentAction: 'researching' }],
      { paused: false, queenWorking: true }
    )
    expect(liveSynced.queenWorking).toBe(true)
    expect(liveSynced.cities[0]?.queenWorking).toBe(true)
    expect(liveSynced.cities[0]?.sectors[0]?.agents[0]?.busy).toBe(true)
    expect(liveSynced.activeDispatches).toHaveLength(0)

    const pausedSynced = syncLiveHiveWorld(
      liveSynced,
      [{ displayName: 'Исследователь архитектуры', role: 'executor', currentAction: 'researching' }],
      { paused: true, queenWorking: true }
    )
    expect(pausedSynced.paused).toBe(true)
    expect(pausedSynced.queenWorking).toBe(false)
    expect(pausedSynced.cities[0]?.sectors[0]?.agents[0]?.busy).toBe(false)
    expect(pausedSynced.activeDispatches).toHaveLength(0)

    const staleAgentWorld = {
      ...reading,
      activeDispatches: [],
      cities: reading.cities.map((city) => ({
        ...city,
        sectors: city.sectors.map((sector) => ({
          ...sector,
          agents: sector.agents.map((agent) => ({
            ...agent,
            busy: true,
            activeTripId: 'stale-trip'
          }))
        }))
      }))
    }
    const clearedStale = syncLiveHiveWorld(staleAgentWorld, [], {
      paused: false,
      queenWorking: true
    })
    expect(clearedStale.cities[0]?.sectors[0]?.agents[0]?.busy).toBe(false)
    expect(clearedStale.cities[0]?.sectors[0]?.agents[0]?.activeTripId).toBeNull()

    const mismatchedWorld = {
      ...reading,
      cities: reading.cities.map((city) => ({
        ...city,
        sectors: city.sectors.map((sector) => ({
          ...sector,
          agents: [
            {
              id: 'agent-scout',
              name: 'Разведчик workspace',
              role: 'executor' as const,
              sectorId: sector.id,
              topic: 'Разведчик workspace',
              busy: true,
              activeTripId: 'trip-scout'
            },
            {
              id: 'agent-planner',
              name: 'Исследователь планов',
              role: 'executor' as const,
              sectorId: sector.id,
              topic: 'Исследователь планов',
              busy: true,
              activeTripId: 'trip-planner'
            }
          ]
        }))
      })),
      activeDispatches: [
        {
          id: 'trip-scout',
          cityId: reading.primaryCityId,
          agentId: 'agent-scout',
          role: 'executor' as const,
          pulseKind: 'task' as const,
          fromNodeId: reading.primaryCityId,
          toNodeId: 'agent-scout',
          startedAtMs: 100
        },
        {
          id: 'trip-planner',
          cityId: reading.primaryCityId,
          agentId: 'agent-planner',
          role: 'executor' as const,
          pulseKind: 'task' as const,
          fromNodeId: reading.primaryCityId,
          toNodeId: 'agent-planner',
          startedAtMs: 200
        }
      ]
    }
    const noWrongHighlight = syncLiveHiveWorld(
      mismatchedWorld,
      [{ displayName: 'Разработчик безопасности', role: 'developer', currentAction: 'executing' }],
      { paused: false, queenWorking: true }
    )
    const agentsAfterMismatch = noWrongHighlight.cities[0]?.sectors[0]?.agents ?? []
    expect(agentsAfterMismatch.every((agent) => !agent.busy && agent.activeTripId === null)).toBe(true)
    const liveAgent = noWrongHighlight.cities[0]?.sectors.flatMap((sector) => sector.agents)
      .find((agent) => agent.name === 'Разработчик безопасности')
    expect(liveAgent?.busy).toBe(true)
    expect(noWrongHighlight.activeDispatches).toHaveLength(0)

    const withSecurityDev = {
      ...mismatchedWorld,
      cities: mismatchedWorld.cities.map((city) => ({
        ...city,
        sectors: city.sectors.map((sector) => ({
          ...sector,
          agents: [
            ...sector.agents,
            {
              id: 'agent-sec',
              name: 'Разработчик безопасности',
              role: 'executor' as const,
              sectorId: sector.id,
              topic: 'Разработчик безопасности',
              busy: false,
              activeTripId: null
            }
          ]
        }))
      }))
    }
    const exactHighlight = syncLiveHiveWorld(
      withSecurityDev,
      [{ displayName: 'Разработчик безопасности', role: 'developer', currentAction: 'executing' }],
      { paused: false, queenWorking: true }
    )
    const agentsAfterExact = exactHighlight.cities[0]?.sectors[0]?.agents ?? []
    expect(agentsAfterExact.filter((agent) => agent.busy).map((agent) => agent.id)).toEqual(['agent-sec'])
    expect(exactHighlight.activeDispatches).toHaveLength(0)

    const duplicateIdWorld = {
      ...mismatchedWorld,
      cities: mismatchedWorld.cities.map((city) => ({
        ...city,
        sectors: city.sectors.map((sector) => ({
          ...sector,
          agents: sector.agents.map((agent) => ({ ...agent, id: 'duplicate-agent-id' }))
        }))
      }))
    }
    const oneActiveWithDuplicateMapIds = syncLiveHiveWorld(
      duplicateIdWorld,
      [{ displayName: 'Разведчик workspace', role: 'developer', currentAction: 'executing' }],
      { paused: false, queenWorking: true }
    )
    const duplicateIdAgents = oneActiveWithDuplicateMapIds.cities[0]?.sectors.flatMap((sector) => sector.agents) ?? []
    expect(duplicateIdAgents.filter((agent) => agent.busy)).toHaveLength(1)
  })
})

describe('карта выбранного проекта', () => {
  it('only assigns legacy agents when there is a single project', () => {
    const agents = [
      { id: 'a', projectId: 'project-a' },
      { id: 'b', projectId: 'project-b' },
      { id: 'legacy' }
    ]
    expect(activeAgentsForProject(agents, 'project-a', 2).map((agent) => agent.id)).toEqual(['a'])
    expect(activeAgentsForProject(agents, 'project-a', 1).map((agent) => agent.id)).toEqual(['a', 'legacy'])
  })

  it('matches a registered project by its normalized checkout path', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 3,
      agentCount: 5,
      remodelSeed: 0
    })
    const cities = world.cities.map((city, index) => ({
      ...city,
      projectPath: index === 2 ? 'C:\\Repos\\Workspace\\OtherRepo' : `C:\\Repos\\Project-${index}`
    }))
    const withProjectPaths = { ...world, cities }

    expect(
      findHoneycombProjectCity(withProjectPaths, {
        path: 'c:/repos/workspace/otherrepo/',
        name: 'renamed display name'
      })?.id
    ).toBe(cities[2]?.id)
  })

  it('supports older daemon snapshots by a unique project name', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 2,
      agentCount: 2,
      remodelSeed: 0
    })

    expect(
      findHoneycombProjectCity(world, { path: 'D:\\Repos\\CodexGUI', name: 'CodexGUI' })?.id
    ).toBe(world.cities[1]?.id)
  })

  it('does not guess between duplicate project names when path identity is missing', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 2,
      agentCount: 2,
      remodelSeed: 0
    })
    const cities = world.cities.map((city) => ({ ...city, projectName: 'Shared' }))

    expect(
      findHoneycombProjectCity({ ...world, cities }, { path: 'D:\\Repos\\Shared', name: 'Shared' })
    ).toBeNull()
  })

  it('projects exactly one city at the origin and drops other cities links', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 3,
      agentCount: 5,
      remodelSeed: 0
    })
    const selectedCity = world.cities[2]!
    const selectedWorld = selectHoneycombCityWorld(world, selectedCity.id)

    expect(selectedWorld?.primaryCityId).toBe(selectedCity.id)
    expect(selectedWorld?.cities).toHaveLength(1)
    expect(selectedWorld?.cities[0]?.worldCenterX).toBe(0)
    expect(selectedWorld?.cities[0]?.worldCenterY).toBe(0)
    expect(selectedWorld?.intercityLinks).toHaveLength(0)
    expect(selectedWorld?.activeDispatches.every((dispatch) => dispatch.cityId === selectedCity.id)).toBe(true)
  })
})

describe('Hive Studio app (2D)', () => {
  afterEach(() => {
    cleanup()
  })

  it('renders synthetic settings projects, routes and rate limits without a shell API', async () => {
    const user = userEvent.setup()
    render(<StudioApp />)
    await user.click(screen.getByRole('button', { name: 'Настройки улья' }))
    const dialog = screen.getByRole('dialog', { name: 'Настройки улья' })
    expect(within(dialog).getByTestId('watched-repositories-section').querySelectorAll('.hive-watched-repos__item')).toHaveLength(2)
    expect(within(dialog).getByText('Не запущен')).toBeTruthy()
    await user.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))
    expect(within(dialog).getByRole('combobox', { name: 'Провайдер Улья' })).toHaveProperty('value', 'literouter')
    expect(within(dialog).getByRole('combobox', { name: 'Резервный провайдер Улья' })).toHaveProperty('value', 'rout')
    await user.click(within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' }))
    expect(within(dialog).getByLabelText('Лимиты основного маршрута Улья RPM')).toHaveProperty('value', '9')
    expect(within(dialog).getByLabelText('Лимиты резервного маршрута Улья RPM')).toHaveProperty('value', '4')
  })

  it('показывает ошибку и повторное поручение при ручной смене этапов', async () => {
    const user = userEvent.setup()
    render(<StudioApp />)
    await user.click(screen.getByRole('button', { name: 'Открыть пульт' }))
    const mode = screen.getByRole('combobox', { name: 'Режим' })
    await user.selectOptions(mode, 'solo')
    expect(screen.getByText('Обдумывает задачу')).toBeTruthy()
    expect(screen.queryByText('Поручение от Королевы')).toBeNull()
    await user.selectOptions(mode, 'retry')
    const next = screen.getByRole('button', { name: 'Следующий этап' })
    await user.click(next)
    await user.click(next)
    expect(screen.getByText('Ошибка', { selector: 'small' })).toBeTruthy()
    expect(document.querySelector('.hive-activity-row[data-failed]')).toBeTruthy()
    await user.click(next)
    expect(screen.getByText('Повторяет попытку')).toBeTruthy()
  })

  it('пауза пульта останавливает сцену, а снятие паузы возобновляет агентов', async () => {
    const user = userEvent.setup()
    render(<StudioApp />)
    await user.click(screen.getByRole('button', { name: 'Открыть пульт' }))
    const toggle = screen.getByRole('checkbox', { name: 'Пауза Улья (пульсы остановлены)' })
    const scene = screen.getByTestId('hive-city-scene')
    expect(scene.getAttribute('data-paused')).toBe('false')
    expect(scene.getAttribute('data-visible-active-agents')).toBe('5')
    await user.click(toggle)
    expect(scene.getAttribute('data-paused')).toBe('true')
    expect(scene.getAttribute('data-visible-active-agents')).toBe('0')
    await user.click(toggle)
    expect(scene.getAttribute('data-paused')).toBe('false')
    expect(scene.getAttribute('data-visible-active-agents')).toBe('5')
  })

  it('между событиями агенты остаются активными без повторных поручений', async () => {
    const user = userEvent.setup()
    render(<StudioApp />)
    await user.click(screen.getByRole('button', { name: 'Открыть пульт' }))
    const toggle = screen.getByRole('checkbox', { name: 'Работа между событиями' })
    expect(screen.getAllByText('Поручение от Королевы')).toHaveLength(2)
    expect(screen.getByText('Чтение файла')).toBeTruthy()
    await user.click(toggle)
    expect(screen.queryByText('Поручение от Королевы')).toBeNull()
    expect(screen.queryByText('Чтение файла')).toBeNull()
    expect(screen.getByTestId('hive-city-scene').getAttribute('data-visible-active-agents')).toBe('5')
    await user.click(toggle)
    expect(screen.getByText('Анализ для Королевы')).toBeTruthy()
  })

  it('renders 2D canvas scene and updates sectors when adding/removing agents', async () => {
    const user = userEvent.setup()
    render(<StudioApp />)
    expect(screen.getByRole('heading', { name: 'Улей' }).closest('.topbar')).toBeTruthy()
    expect(screen.getByRole('region', { name: 'Улей (Hive)' }).matches('.shell--hive .main__scroll > .hive-console')).toBe(true)
    expect(screen.getByRole('button', { name: 'Увеличить масштаб' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Активность' })).toBeTruthy()
    await user.click(screen.getByRole('button', { name: 'Открыть пульт' }))

    const scene = screen.getByTestId('hive-city-scene')
    expect(scene.getAttribute('data-visible-active-agents')).toBe('5')
    expect(scene.getAttribute('data-mode')).toBe('2d-canvas')
    expect(screen.getByTestId('hive-city-canvas')).toBeTruthy()
    expect(screen.getByTestId('studio-agent-summary').textContent).toContain('агентов: 5 · секторов: 4')
    const projectSelector = screen.getByRole('combobox', { name: 'Выбор проекта Улья' })
    const initialCityId = screen.getByTestId('hive-city-scene').getAttribute('data-city-id')
    expect(initialCityId).toBeTruthy()

    await user.selectOptions(projectSelector, 'city-ext-1')
    expect(screen.getByTestId('hive-city-scene').getAttribute('data-city-id')).toBe('city-ext-1')

    await user.click(screen.getByRole('button', { name: 'Добавить агента' }))
    await user.click(screen.getByRole('button', { name: 'Добавить агента' }))
    expect(screen.getByTestId('studio-agent-summary').textContent).toContain('агентов: 7 · секторов: 4')

    await user.click(screen.getByRole('button', { name: 'Убрать агента' }))
    expect(screen.getByTestId('studio-agent-summary').textContent).toContain('агентов: 6 · секторов: 4')
  })
})
