import { useEffect, useMemo, useState } from 'react'
import type { CoreEvent } from '@shared/api'
import { executionDuration, executionStepsWithoutTranscriptDuplicates, projectExecution } from './agent-execution'
import { translate } from './i18n'
import { toolLabel } from './tool-names'

const stateLabels = {
  running: 'В работе',
  waiting: 'Ожидает разрешения',
  completed: 'Завершено',
  failed: 'Ошибка',
  stopped: 'Остановлено',
  unknown: 'Состояние неизвестно'
} as const

export function AgentExecutionDetails({ events, transcriptTools = [] }: { readonly events: readonly CoreEvent[]; readonly transcriptTools?: readonly string[] }): React.JSX.Element {
  const execution = useMemo(() => projectExecution(events), [events])
  const [now, setNow] = useState(Date.now)
  const live = execution.state === 'running' || execution.state === 'waiting'
  useEffect(() => {
    if (!live || execution.started === undefined) return
    const timer = window.setInterval(() => setNow(Date.now()), 1000)
    return () => window.clearInterval(timer)
  }, [live, execution.started])
  const elapsed = executionDuration(execution.started, live ? now : execution.ended)
  const steps = executionStepsWithoutTranscriptDuplicates(execution.steps, transcriptTools)
  const last = execution.steps.at(-1)
  const showCurrent = last?.kind === 'tool' && steps.includes(last)

  return (
    <details className="execution-details">
      <summary>
        <span className={'execution-details__dot execution-details__dot--' + execution.state} aria-hidden="true" />
        <strong>{translate('Ход выполнения')}</strong>
        <span>{translate(stateLabels[execution.state])}</span>
        {live && last && showCurrent ? <span className="execution-details__current">{translate(toolLabel(last.label))}</span> : null}
        {elapsed ? <time className="execution-details__time">{elapsed}</time> : null}
      </summary>
      {steps.length > 0 || transcriptTools.length === 0 ? <ol>
        {steps.map(step => {
          const duration = executionDuration(step.started, step.ended)
          return (
            <li key={step.id}>
              <div className="execution-details__step">
                <span>{translate(toolLabel(step.label))}</span>
                {duration ? <time>{duration}</time> : null}
                {step.pending && live ? <small>{translate('Результат ещё не получен')}</small> : null}
              </div>
              {step.detail ? <pre>{step.detail}</pre> : null}
            </li>
          )
        })}
        {steps.length === 0 && transcriptTools.length === 0 ? <li>{translate('Подробные этапы пока не получены')}</li> : null}
      </ol> : null}
    </details>
  )
}
