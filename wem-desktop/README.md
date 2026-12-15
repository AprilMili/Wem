# wem-desktop

Wem 的桌面端（Electron）。主进程只做三件事：托管 daemon、管窗口、白名单 IPC；业务全在
渲染进程，直连 daemon 的 WebSocket。架构与产品决定在 `docs/06-clients/desktop/`，这里不重复。

## 开发

```sh
npm install
npm run dev          # electron-vite dev：开发期按 cargo run -p wem -- daemon 拉 daemon
npm run typecheck    # 主进程 / 渲染进程 / 测试 / e2e 四份 tsconfig
npm test             # node --test src/**/*.test.ts
npm run lint
npm run e2e          # 自测台：沙箱里拉 daemon + 浏览器跑 renderer，见 e2e/harness.ts
```

打包：`npm run build:win` / `build:mac`（electron-builder；daemon 可执行文件取自
`../wem-rs/target/release/`，先在那里 `cargo build --release -p wem`）。

## 目录

| 路径 | 放什么 |
|---|---|
| `src/main/` | 主进程：daemon 托管（supervisor/）、菜单、托盘、窗口、IPC |
| `src/preload/` | contextBridge 白名单桥，通道表在 `src/shared/ipcChannels.ts` |
| `src/shared/` | 主进程与渲染进程共用的类型 |
| `src/renderer/src/api/` | daemon 的客户端：WebSocket JSON-RPC、生成物（generated/，勿手改） |
| `src/renderer/src/layout/` | 上下文（个人空间 / 工作台）与窗口区模型 |
| `src/renderer/src/stores/` | zustand 状态 |
| `src/renderer/src/components/` | 界面：布局壳、对话、块编辑器、文件预览、设置 |
| `e2e/` | 自测台与冒烟脚本 |