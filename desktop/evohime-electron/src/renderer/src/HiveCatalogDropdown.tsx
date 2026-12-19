import { ModelDropdown } from './ModelPicker'
import { translate } from './i18n'

/** Selects a provider model for the settings draft without saving it. */
export function HiveCatalogDropdown({ models, current, includeCurrent, label, disabled, onSelect }: {
  models: readonly string[]
  current: string
  includeCurrent: boolean
  label: string
  disabled: boolean
  onSelect: (model: string) => void
}): React.JSX.Element {
  const values = current && includeCurrent && !models.includes(current) ? [current, ...models] : models
  return <div className="hive-model-picker">
    <ModelDropdown
      label={label}
      models={[
        { value: '', label: translate('По умолчанию провайдера'), favorite: false },
        ...values.map((value) => ({ value, label: value, favorite: false }))
      ]}
      current={current}
      onSelect={onSelect}
      disabled={disabled}
    />
  </div>
}
