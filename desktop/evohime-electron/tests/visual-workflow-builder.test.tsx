// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { CoreEvent, EvoHimeApiV1, RendererCommand } from '../src/shared/api'
import { VisualWorkflowBuilderPanel } from '../src/renderer/src/VisualWorkflowBuilderPanel'

const calls: Array<{ command: string; payload: unknown }> = []
const apiResult = { ok: true, value: { accepted: true } } as never

beforeEach(() => {
  calls.length = 0
  const api: EvoHimeApiV1 = { apiVersion: 1, invoke: (async (command: RendererCommand, payload: unknown) => { calls.push({ command, payload }); return apiResult }) as EvoHimeApiV1['invoke'], subscribe: () => () => {}, writeClipboardText: async () => true, openExternal: async () => true, pathForFile: () => '' }
  Object.defineProperty(window, 'evohime', { value: Object.freeze({ v1: api }), configurable: true })
})
afterEach(() => cleanup())

function event(payload: Record<string, unknown>): CoreEvent { return { sequenceId: 1, taskId: '', eventType: 'workflow_builder.result', payload: JSON.stringify(payload) } }

describe('VisualWorkflowBuilderPanel', () => {
  it('отправляет bounded validate через typed bridge', async () => {
    render(<VisualWorkflowBuilderPanel connection="connected" events={[]} workspace="C:\\work" draftId="builder-draft" ownerScope={null} />)
    fireEvent.change(screen.getByLabelText('Workflow draft JSON'), { target: { value: '{"contract_version":"visual-workflow-builder/v1"}' } })
    fireEvent.click(screen.getByRole('button', { name: 'Проверить draft' }))
    await waitFor(() => expect(calls[0].command).toBe('workflowBuilder.command'))
    expect((calls[0].payload as { operation: string }).operation).toBe('validate')
  })

  it('восстанавливает явно выбранный recipe draft при открытии Builder', async () => {
    render(
      <VisualWorkflowBuilderPanel
        connection="connected"
        events={[]}
        workspace="C:\\work"
        draftId="recipe-fork-1"
        ownerScope="C:\\work"
      />,
    )
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(calls[0].command).toBe('workflowBuilder.command')
    expect(calls[0].payload).toMatchObject({ operation: 'recover', draftId: 'recipe-fork-1' })
  })

  it('не публикует без Core-issued handoff', () => {
    render(<VisualWorkflowBuilderPanel connection="connected" events={[event({ status: 'valid' })]} workspace="C:\\work" draftId="builder-draft" ownerScope={null} />)
    expect(screen.getByRole('button', { name: 'Опубликовать' }).hasAttribute('disabled')).toBe(true)
  })

  it('показывает Core catalog с exact block identity и typed ports', () => {
    render(<VisualWorkflowBuilderPanel connection="connected" events={[event({
      status: 'catalog',
      draft_id: 'builder-draft',
      blocks: [{
        block_id: 'core.context.provider',
        block_version: 1,
        display_name: 'Контекстный провайдер',
        action_kind: 'context_provider',
        adapter_id: 'workflow.context_provider',
        capability_id: 'workflow.node_execute_plan',
        input_schema_hash: 'sha256:input',
        output_schema_hash: 'sha256:output',
        descriptor_hash: 'sha256:descriptor',
        service_id: 'workflow-engine',
        service_version: '1.0.0',
        service_capability_id: 'workflow.node_execute_plan',
        required_service_permissions: ['workflow.execute'],
        registration_state: 'registered',
        compatibility_state: 'compatible',
        lifecycle_state: 'available',
        trust_owner: 'Core.ModuleRegistry',
        trust_state: 'registration_only',
        signature_status: 'not_exposed_by_module_registry',
        reason_code: '',
        inputs: [],
        outputs: [{ name: 'evidence', value_type: 'json', required: false }]
      }]
    })]} workspace="C:\\work" draftId="builder-draft" ownerScope={null} />)
    expect(screen.getByRole('region', { name: 'Каталог возможностей' })).toBeTruthy()
    expect(screen.getByText('core.context.provider@1')).toBeTruthy()
    expect(screen.getByText('Выходы: evidence:json')).toBeTruthy()
    expect(screen.getByText(/Состояние: available/)).toBeTruthy()
    expect(screen.getByText(/workflow.execute/)).toBeTruthy()
    expect(screen.getByText(/not_exposed_by_module_registry/)).toBeTruthy()
    expect(screen.getByText(/sha256:descriptor/)).toBeTruthy()
  })
  it('renders a legacy catalog without additive readiness metadata', () => {
    render(<VisualWorkflowBuilderPanel connection="connected" events={[event({
      status: 'catalog', draft_id: 'builder-draft', blocks: [{
        block_id: 'core.context.provider', block_version: 1, display_name: 'Context',
        action_kind: 'context_provider', inputs: [], outputs: []
      }]
    })]} workspace="C:/work" draftId="builder-draft" ownerScope={null} />)
    expect(screen.getByText('core.context.provider@1')).toBeTruthy()
    expect(screen.getByText(/Состояние: unknown/)).toBeTruthy()
  })

})
