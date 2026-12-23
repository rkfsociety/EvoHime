import { UiIcon } from './UiIcon'
import { useState } from 'react'

import type { ChatThinkingLevel } from '@shared/api'

import { translate } from './i18n'

const OPTIONS: readonly { readonly value: ChatThinkingLevel; readonly label: string }[] = [
  { value: 'auto', label: 'Авто' },
  { value: 'off', label: 'Выкл' },
  { value: 'low', label: 'Низкий' },
  { value: 'medium', label: 'Средний' },
  { value: 'high', label: 'Высокий' },
  { value: 'max', label: 'Максимальный' }
]

export interface ThinkingEffortPickerProps {
  readonly value: ChatThinkingLevel
  readonly disabled?: boolean
  readonly onChange: (value: ChatThinkingLevel) => void
}

/** Independent composer control for the model's reasoning effort. */
export function ThinkingEffortPicker({ value, disabled = false, onChange }: ThinkingEffortPickerProps): React.JSX.Element {
  const [open, setOpen] = useState(false)
  const visibleValue = value === 'xhigh' ? 'max' : value
  const selectedLabel = OPTIONS.find((option) => option.value === visibleValue)?.label ?? 'Авто'

  return (
    <div className="thinking-effort-picker">
      <button
        type="button"
        className="thinking-effort-picker__button"
        aria-label={translate('Усилие размышления')}
        aria-haspopup="listbox"
        aria-expanded={open}
        title={`${translate('Усилие размышления')}: ${translate(selectedLabel)}`}
        disabled={disabled}
        onClick={() => setOpen((current) => !current)}
      >
        <span>{translate('Усилие')}</span>
        <span className="thinking-effort-picker__value">{translate(selectedLabel)}</span>
        <UiIcon name="chevron-down" size={12} />
      </button>
      {open ? (
        <div className="thinking-effort-picker__menu" role="listbox" aria-label={translate('Усилие размышления')}>
          {OPTIONS.map((option) => (
            <button
              key={option.value}
              type="button"
              role="option"
              aria-selected={visibleValue === option.value}
              onClick={() => {
                onChange(option.value)
                setOpen(false)
              }}
            >
              {translate(option.label)}
            </button>
          ))}
        </div>
      ) : null}
    </div>
  )
}
