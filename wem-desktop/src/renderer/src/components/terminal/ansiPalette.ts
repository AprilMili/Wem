/**
 * 终端 ANSI 16 色：亮暗两套内置
 *
 * 终端 ANSI 色暂不进主题系统（等主题二期），也不新增角色：这里是两套固定的十六色，
 * 由 terminalTheme 随当前模式挑一套。取值从 tokens.css 的语法色与状态色推出来（红用
 * danger、绿用 syntax-string / success、黄用 warning / syntax-number、蓝用 syntax-variable、
 * 紫用 syntax-meta、青用 syntax-type、灰用中性文字），亮色压在 code-bg 亮底上、暗色压在
 * code-bg 暗底上，十六色对各自背景都不低于 4.5:1；亮色下「亮」一档是更深更实（浅底上要跳出来），
 * 暗色下才是更浅。
 */

import type { Mode } from '../../../../shared/themeDocument'

export type AnsiColorName =
  | 'black'
  | 'red'
  | 'green'
  | 'yellow'
  | 'blue'
  | 'magenta'
  | 'cyan'
  | 'white'
  | 'brightBlack'
  | 'brightRed'
  | 'brightGreen'
  | 'brightYellow'
  | 'brightBlue'
  | 'brightMagenta'
  | 'brightCyan'
  | 'brightWhite'

export type AnsiPalette = Record<AnsiColorName, string>

export const ANSI_PALETTE: Record<Mode, AnsiPalette> = {
  light: {
    black: '#2d2925',
    red: '#9e2d28',
    green: '#326234',
    yellow: '#7b5117',
    blue: '#214f7c',
    magenta: '#743f6f',
    cyan: '#006060',
    white: '#66625e',
    brightBlack: '#6f6a64',
    brightRed: '#b53a33',
    brightGreen: '#377239',
    brightYellow: '#8a5e19',
    brightBlue: '#2c649a',
    brightMagenta: '#8f5289',
    brightCyan: '#087474',
    brightWhite: '#55514d',
  },
  dark: {
    black: '#3b3734',
    red: '#e9897e',
    green: '#93c794',
    yellow: '#e7b780',
    blue: '#96bbe3',
    magenta: '#d9a3d3',
    cyan: '#84c9c8',
    white: '#d0cdc9',
    brightBlack: '#928e8a',
    brightRed: '#f2a49a',
    brightGreen: '#a6ddb8',
    brightYellow: '#f0cfa0',
    brightBlue: '#b3cdee',
    brightMagenta: '#e6bde1',
    brightCyan: '#a2dcda',
    brightWhite: '#eae7e3',
  },
}