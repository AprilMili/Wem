/**
 * QuestionPanel — 提问面板：模型让用户在选项里挑（可多选、可写其它答案、可跳过）
 */

import { useState } from 'react'
import { Brain, Check } from 'lucide-react'
import type { QuestionAnswerView } from '@/api/generated/QuestionAnswerView'
import type { UserQuestionView } from '@/api/generated/UserQuestionView'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'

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
    <div className="mx-3 mb-2 flex shrink-0 flex-col gap-3 rounded-md bg-surface p-3">
      {/* 问题多起来也不能把消息流挤没：题面自己滚，底下的提交永远是最后一格 */}
      <div className="flex max-h-64 flex-col gap-3 overflow-y-auto [scrollbar-gutter:stable]">
        {questions.map((question) => (
          <div key={question.id} className="space-y-2">
            <div className="flex items-center gap-2">
              <Brain className="h-4 w-4 shrink-0 text-primary" />
              <span className="text-sm font-medium">{question.header}</span>
              <span className="text-xs text-muted-foreground">{question.question}</span>
            </div>
            {question.detail && <p className="ml-6 text-xs text-muted-foreground">{question.detail}</p>}
            <div className="ml-6 flex flex-col gap-2">
              {question.options.map((option, index) => {
                const active = selected[question.id]?.includes(index) ?? false
                return (
                  <Button
                    key={`${question.id}-${index}`}
                    variant="secondary"
                    onClick={() => choose(question, index)}
                    className={`h-auto w-full flex-col items-start gap-0.5 whitespace-normal rounded-md px-3 py-2 text-left text-xs font-normal ${
                      active
                        ? 'bg-primary/10 text-foreground ring-1 ring-inset ring-primary/30'
                        : 'bg-background text-muted-foreground'
                    }`}
                  >
                    <span className="font-medium">{option.label}</span>
                    {option.description && (
                      <span className="block text-xs font-normal text-muted-foreground">{option.description}</span>
                    )}
                  </Button>
                )
              })}
              <Input
                value={custom[question.id] ?? ''}
                onChange={(event) =>
                  setCustom((current) => ({ ...current, [question.id]: event.target.value }))
                }
                placeholder="其它答案（可选）"
                className="text-xs"
              />
            </div>
          </div>
        ))}
      </div>
      <div className="flex justify-end gap-2">
        <Button variant="ghost" size="sm" onClick={() => onAnswer(null)} className="text-muted-foreground">
          跳过
        </Button>
        <Button size="sm" disabled={!complete} onClick={submit}>
          <Check /> 提交
        </Button>
      </div>
    </div>
  )
}