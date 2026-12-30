import { useCallback, useEffect, useState } from 'react'

import type { ChatSummary } from '@shared/api'
import { PERSONAL_CHAT_TITLE } from '@shared/personal-chat'

import { BrandLotus } from './BrandLotus'
import { useShellApi } from './shell-api'
import { translate, useAppLocale, useT } from './i18n'
import { UiIcon, type UiIconName } from './UiIcon'

/**
 * What the user sees before a conversation is open.
 *
 * Not a placeholder: it greets by name, offers the work already started in
 * this project, and suggests concrete first tasks. The composer below stays
 * usable — typing there creates the chat, so nothing has to be set up first.
 */

interface HomeSuggestion {
  readonly ru: string
  readonly en: string
  readonly icon: UiIconName
}

const SUGGESTIONS: readonly HomeSuggestion[] = [
  { ru: 'Изучи проект и расскажи, как он устроен', en: 'Explore the project and explain how it works', icon: 'compass' },
  { ru: 'Найди, где обрабатываются ошибки, и покажи слабые места', en: 'Find where errors are handled and point out weaknesses', icon: 'alert-triangle' },
  { ru: 'Запусти тесты и объясни, что упало', en: 'Run the tests and explain what failed', icon: 'check-circle' },
  { ru: 'Опиши, что делает этот модуль', en: 'Describe what this module does', icon: 'box' }
]

export interface HomeScreenProps {
  readonly workspace: string | null
  readonly personalChat?: boolean
  readonly pendingApprovals: number
  readonly onOpenApprovals: (() => void) | undefined
  readonly identityName: string | null
  readonly onOpenChat: (chatId: string) => void
  readonly onPickSuggestion: (prompt: string) => void
  readonly suggestionsPlacement?: 'inside' | 'after-composer'
  /** Reloaded when the chat list changes elsewhere. */
  readonly revision: number
}

export function HomeScreen({
  workspace,
  personalChat = false,
  identityName,
  pendingApprovals,
  onOpenApprovals,
  onOpenChat,
  onPickSuggestion,
  suggestionsPlacement = 'inside',
  revision
}: HomeScreenProps): React.JSX.Element {
  const t = useT()
  const locale = useAppLocale()
  const api = useShellApi()
  const [recent, setRecent] = useState<readonly ChatSummary[]>([])

  const load = useCallback(async () => {
    if (!api || personalChat || workspace === null) {
      setRecent([])
      return
    }
    const outcome = await api.invoke('chat.list', { workspacePath: workspace })
    if (outcome.ok) setRecent(outcome.value.slice(0, 5))
  }, [api, workspace, personalChat])

  useEffect(() => {
    void load()
  }, [load, revision])

  return (
    <div className="home">
      {personalChat ? (
        <span className="home__logo home__personal-logo" aria-hidden="true">
          <UiIcon name="message" size={44} />
        </span>
      ) : (
        <span className="home__logo lotus-stage">
          <BrandLotus size={160} className="hero-lotus" />
        </span>
      )}
      <h2 className="home__greeting">
        {translate(personalChat ? t(PERSONAL_CHAT_TITLE) : identityName ? t('Чем займёмся, {name}?').replace('{name}', identityName) : t('Чем займёмся?'))}
      </h2>
      <p className="home__subtitle">
        {translate(personalChat
          ? t('Здесь можно общаться с Евой без проекта. История беседы сохраняется.')
          : workspace === null
          ? t('Это обычный диалог без проекта. Выбранная модель ответит на твой вопрос.')
          : t('Проект {name}. Опиши задачу внизу — я создам чат и возьмусь за неё.').replace('{name}', projectName(workspace)))}
      </p>

      {pendingApprovals > 0 && onOpenApprovals && (
        <button type="button" className="home-attention" onClick={onOpenApprovals}>
          <UiIcon name="alert-triangle" /> {t('Ожидают разрешения')} · {pendingApprovals}
          <UiIcon name="chevron-right" />
        </button>
      )}
      <div className="home__cards">
        {!personalChat && recent.length > 0 ? (
          <section className="home__section home__section--recents" aria-label={t('Недавние чаты')}>
            <h3>{t('Продолжить')}</h3>
            <ul className="home__chats">
              {recent.map((chat) => (
                <li key={chat.id}>
                  <button type="button" onClick={() => onOpenChat(chat.id)}>
                    <span className="home__chat-title">{chat.title}</span>
                    <span className="home__chat-meta">
                      {translate(chat.messageCount > 0 ? plural(chat.messageCount, locale) : t('пусто'))}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </section>
        ) : null}

        {!personalChat && workspace !== null && suggestionsPlacement === 'inside' ? (
          <HomeSuggestions onPickSuggestion={onPickSuggestion} />
        ) : null}
      </div>
    </div>
  )
}

export function HomeSuggestions({ onPickSuggestion }: { readonly onPickSuggestion: (prompt: string) => void }): React.JSX.Element {
  const t = useT()
  const locale = useAppLocale()
  return (
    <section className="home__section home__section--suggestions" aria-label={t('С чего начать')}>
      <h3>{t('С чего начать')}</h3>
      <ul className="home__suggestions">
        {SUGGESTIONS.map((suggestion) => (
          <li key={suggestion.ru}>
            <button type="button" onClick={() => onPickSuggestion(locale === 'en' ? suggestion.en : suggestion.ru)}>
              <span className="home__suggestion-icon" aria-hidden="true">
                <UiIcon name={suggestion.icon} size={16} />
              </span>
              <span className="home__suggestion-text">
                {translate(locale === 'en' ? suggestion.en : suggestion.ru)}
              </span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  )
}

function projectName(workspace: string): string {
  const parts = workspace.split(/[\\/]/).filter((part) => part.length > 0)
  return parts.at(-1) ?? workspace
}

function plural(count: number, locale: 'ru' | 'en'): string {
  if (locale === 'en') return `${count} ${count === 1 ? 'message' : 'messages'}`
  const tail = count % 10
  const teen = count % 100
  if (teen >= 11 && teen <= 14) return `${count} сообщений`
  if (tail === 1) return `${count} сообщение`
  if (tail >= 2 && tail <= 4) return `${count} сообщения`
  return `${count} сообщений`
}
