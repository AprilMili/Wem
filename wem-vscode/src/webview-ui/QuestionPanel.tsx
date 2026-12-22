/**
 * QuestionPanel — 提问面板：模型让用户在选项里挑（可多选、可写其它答案），正交回 daemon
 */

import { useState } from 'react'
import { resolveQuestions } from './chatApi'
import type { ChatState } from './chatState'
import type { QuestionAnswerView } from './generated/QuestionAnswerView'

export function QuestionPanel({
  sessionId,
  questions,
  onResolved,
}: {
  sessionId: string
  questions: ChatState['pendingQuestions']
  onResolved(): void
}): React.ReactElement {
  const [selected, setSelected] = useState<number[][]>(() =>
    questions.map(() => [0]),
  )
  const [custom, setCustom] = useState<string[]>(() => questions.map(() => ''))
  const [error, setError] = useState<string | null>(null)

  async function submit(): Promise<void> {
    try {
      const answers: QuestionAnswerView[] = questions.map((question, index) => ({
        id: question.id,
        selected: selected[index],
        custom: custom[index].trim() || null,
      }))
      await resolveQuestions(sessionId, answers)
      onResolved()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
    }
  }

  return (
    <section className="questions">
      {questions.map((question, questionIndex) => (
        <div key={question.id} className="question">
          <strong>{question.header}</strong>
          <p>{question.question}</p>
          {question.options.map((option, optionIndex) => {
            const checked = selected[questionIndex].includes(optionIndex)
            const toggle = (): void =>
              setSelected((current) => {
                const next = current.map((values) => [...values])
                if (question.multi_select) {
                  next[questionIndex] = valuesToggle(next[questionIndex], optionIndex)
                } else {
                  next[questionIndex] = [optionIndex]
                }
                return next
              })
            return (
              <label key={option.label}>
                <input
                  type={question.multi_select ? 'checkbox' : 'radio'}
                  checked={checked}
                  onChange={toggle}
                />
                <span>{option.label}</span>
              </label>
            )
          })}
          <label>
            <input
              type={question.multi_select ? 'checkbox' : 'radio'}
              checked={selected[questionIndex].includes(-1)}
              onChange={() =>
                setSelected((current) => {
                  const next = current.map((values) => [...values])
                  next[questionIndex] = question.multi_select
                    ? valuesToggle(next[questionIndex], -1)
                    : [-1]
                  return next
                })
              }
            />
            <span>其它…</span>
          </label>
          <input
            value={custom[questionIndex]}
            placeholder="其它…"
            onChange={(event) => {
              setCustom((current) => {
                const next = [...current]
                next[questionIndex] = event.target.value
                return next
              })
              if (!event.target.value.trim()) return
              setSelected((current) => {
                const next = current.map((values) => [...values])
                if (!next[questionIndex].includes(-1)) next[questionIndex].push(-1)
                return next
              })
            }}
          />
        </div>
      ))}
      {error && <div className="error">{error}</div>}
      <button className="primary" onClick={() => void submit()}>
        提交回答
      </button>
    </section>
  )
}

function valuesToggle(values: number[], value: number): number[] {
  return values.includes(value)
    ? values.filter((item) => item !== value)
    : [...values, value]
}