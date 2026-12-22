/**
 * QuestionPanel — 提问面板：模型让用户在选项里挑（可多选、可写其它答案、可跳过）
 */

import { useState } from 'react'
import { Brain, Check } from 'lucide-react'
import type { QuestionAnswerView } from '@/api/generated/QuestionAnswerView'
import type { UserQuestionView } from '@/api/generated/UserQuestionView'

export function QuestionPanel({
  questions,
  onAnswer,
}: {
  questions: UserQuestionView[]
  onAnswer(answers: QuestionAnswerView[] | null): void
}) {
  const [selected, setSelected] = useState<Record<string, number[]>>({})
  const [custom, setCustom] = useState<Record<string, string>>({})

  const choose = (question: UserQuestionView, index: number) => {
    setSelected((current) => ({
      ...current,
      [question.id]: question.multi_select
        ? current[question.id]?.includes(index)
          ? current[question.id].filter((item) => item !== index)
          : [...(current[question.id] ?? []), index].sort((a, b) => a - b)
        : [index],
    }))
  }

  const complete = questions.every((question) => {
    const picked = selected[question.id]?.length ?? 0
    return picked > 0 || (custom[question.id]?.trim().length ?? 0) > 0
  })

  const submit = () => {
    onAnswer(
      questions.map((question) => ({
        id: question.id,
        selected: selected[question.id] ?? [],
        custom: custom[question.id]?.trim() || null,
      })),
    )
  }

  return (
    <div className="shrink-0 border-t border-border p-3 bg-muted/30 space-y-3">
      {questions.map((question) => (
        <div key={question.id} className="space-y-2">
          <div className="flex items-center gap-2">
            <Brain className="h-4 w-4 text-primary shrink-0" />
            <span className="text-sm font-medium">{question.header}</span>
            <span className="text-xs text-muted-foreground">{question.question}</span>
          </div>
          {question.detail && (
            <p className="text-xs text-muted-foreground ml-6">{question.detail}</p>
          )}
          <div className="ml-6 flex flex-col gap-2">
            {question.options.map((option, index) => {
              const active = selected[question.id]?.includes(index) ?? false
              return (
                <button
                  key={`${question.id}-${index}`}
                  onClick={() => choose(question, index)}
                  className={`text-left px-3 py-2 rounded-md border text-xs transition-colors cursor-pointer ${
                    active
                      ? 'border-primary/60 bg-primary/10 text-foreground'
                      : 'border-border bg-background text-muted-foreground hover:bg-accent/40'
                  }`}
                >
                  <span className="font-medium">{option.label}</span>
                  {option.description && (
                    <span className="block text-xs text-muted-foreground">{option.description}</span>
                  )}
                </button>
              )
            })}
            <input
              value={custom[question.id] ?? ''}
              onChange={(event) =>
                setCustom((current) => ({ ...current, [question.id]: event.target.value }))
              }
              placeholder="其它答案（可选）"
              className="px-3 py-2 rounded-md border border-border bg-background text-xs outline-none focus:border-primary/60"
            />
          </div>
        </div>
      ))}
      <div className="flex justify-end gap-2">
        <button
          onClick={() => onAnswer(null)}
          className="px-3 py-1 rounded-md text-xs text-muted-foreground hover:bg-accent cursor-pointer"
        >
          跳过
        </button>
        <button
          disabled={!complete}
          onClick={submit}
          className="flex items-center gap-1 px-3 py-1 rounded-md bg-primary text-primary-foreground text-xs cursor-pointer hover:opacity-90 disabled:opacity-40 disabled:cursor-not-allowed"
        >
          <Check className="h-3 w-3" /> 提交
        </button>
      </div>
    </div>
  )
}