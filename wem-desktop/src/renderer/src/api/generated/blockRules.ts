// This file was generated from wem-knowledge. Do not edit manually.
/** 每种块类型能装什么子块：none 不装，any 装任意块，其余是它唯一能装的那种类型。文档根装任意块。 */
export const BLOCK_CHILDREN = {
  heading: 'none',
  list: 'list_item',
  list_item: 'any',
  blockquote: 'any',
  callout: 'any',
  table: 'none',
  paragraph: 'none',
  code_block: 'none',
  math_block: 'none',
  render: 'none',
  thematic_break: 'none',
  image: 'none',
  audio: 'none',
  video: 'none',
  iframe: 'none',
  embed: 'none',
  file: 'none',
  document_ref: 'none',
} as const;
