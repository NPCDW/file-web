# AGENTS.md

本文件适用于整个仓库，供维护者和编码代理使用。安装、部署、配置默认值和用户操作见 [README.md](README.md)。

## 项目结构

| 路径 | 职责 |
| --- | --- |
| [`src/App.vue`](src/App.vue)、[`src/components/`](src/components/) | Vue 3 工作区界面：登录、导航、列表布局、对话框、设置和编辑器。 |
| 文件列表及批量结果组件 | src/components/FileListing.vue、BatchOutcomes.vue。工作区状态仍由 src/useWorkspace.ts 统一组合。 |
| [`src/useWorkspace.ts`](src/useWorkspace.ts) | 组合工作区状态与对话框。会话和设置分别由 `useWorkspaceSession.ts`、`useWorkspaceSettings.ts` 管理，布局和主题见 `useLayout.ts`、`useTheme.ts`。 |
| [`src/useDirectoryListing.ts`](src/useDirectoryListing.ts)、[`src/workspaceSelection.ts`](src/workspaceSelection.ts) | 目录导航与分页、勾选和路径索引。虚拟列表、框选与拖动见 `useVirtualList.ts`、`useMarqueeSelection.ts`、`useEntryDrag.ts`。 |
| [`src/useFileOperations.ts`](src/useFileOperations.ts)、[`src/useFileContent.ts`](src/useFileContent.ts) | 文件操作、预览与编辑。上传和归档任务分别见 `useUploads.ts`、`useArchive.ts`。 |
| [`src/api.ts`](src/api.ts)、[`src/files.ts`](src/files.ts)、[`src/preferences.ts`](src/preferences.ts) | API 请求与响应类型、文件展示与打开规则、文件偏好及单位转换。 |
| [`src/workspaceTransfer.ts`](src/workspaceTransfer.ts)、[`src/workspaceBatch.ts`](src/workspaceBatch.ts)、[`src/folderUpload.ts`](src/folderUpload.ts) | 冲突预检与确认、批量执行、目录上传；通过注入回调测试，不依赖页面。 |
| [`src/components/CodeEditor.vue`](src/components/CodeEditor.vue)、[`src/editorLanguages.ts`](src/editorLanguages.ts) | Monaco 模型、worker 和语言模式。编辑器按需加载，worker 随应用本地打包。模型与原文的偏移映射见 `editorLineEndings.ts`。 |
| [`src-api/src/main.rs`](src-api/src/main.rs)、[`src-api/src/lib.rs`](src-api/src/lib.rs)、[`src-api/src/routes.rs`](src-api/src/routes.rs) | 加载启动配置、创建 Axum 应用、注册 `/api` 路由及静态前端服务。 |
| [`src-api/src/config.rs`](src-api/src/config.rs)、[`src-api/src/auth.rs`](src-api/src/auth.rs)、[`src-api/src/error.rs`](src-api/src/error.rs) | YAML 与环境变量、令牌和内存会话、API 错误响应。 |
| [`src-api/src/files.rs`](src-api/src/files.rs)、[`src-api/src/files/`](src-api/src/files/) | 管理根目录内的文件操作与类型识别。分页快照、复制、跨盘移动源校验、按挂载点暂存和空间统计分别见 `listing.rs`、`copy.rs`、`move_source.rs`、`staging.rs`、`storage.rs`。 |
| 文本与传输职责 | src-api/src/files/text.rs、transfer.rs、text_metadata.rs。通用文件描述符访问及路径校验仍由 files.rs 管理。 |
| [`src-api/src/archives.rs`](src-api/src/archives.rs) | 归档任务、暂存配额和清理。实际压缩输出见 `src-api/src/archives/output.rs`。 |
| [`Dockerfile`](Dockerfile)、[`docker-compose.yml`](docker-compose.yml)、[Build 工作流](.github/workflows/build.yml) | 镜像构建和测试、容器运行配置、标签触发的 `linux/amd64` / `linux/arm64` 镜像发布。 |

## 产品定位

- 工作区面向大屏环境中的键盘和鼠标操作。不要增加专为触屏或小屏设备设计的交互、布局或适配。
- 不考虑多人同时操作同一实例中的文件所引发的问题。
- 不考虑多个实例挂载同一目录所引发的问题。
- 不考虑在同一台服务器上挂载多个实例所引发的问题。

## 跨端约定

- **API 与会话：** 修改路由、状态码、错误结构或 JSON 字段时，一起核对 `src/api.ts`、Rust 路由与 API 测试。浏览器以同源 Cookie 保持会话；`/api` 的非安全 HTTP 方法一律要求 `X-File-Web: 1`，包括只读的 `POST /api/transfer/check`。普通 API 可使用 Bearer；归档任务必须使用同一个 Cookie 会话创建、查询和下载。不要把令牌写进 URL、浏览器存储或日志，也不要为方便本地开发而打开 CORS。
- **路径与文件安全：** API 使用管理根目录下的相对路径，列表和详情以空串表示根目录。前端预检只用于反馈，后端必须重新校验。沿用 `files.rs` 基于目录文件描述符的访问方式和不跟随符号链接的约束，不要把用户路径直接拼到宿主机路径上访问。
- **写入与传输：** 创建、上传和重命名不得静默覆盖。移动和复制的冲突预检只读，实际执行仍须检查源、目标与选定策略。批量操作逐项报告，不回滚已完成项目，也不自动重试结果不明的写入。文件操作沿用 `App::read/write` 的阻塞 I/O 和写锁边界。上传使用逐文件原始请求体，不是 multipart；接收流时不持有文件写锁，按单文件限制大小。 写接口错误保留 error 文本，并提供 code、outcome 和 paths。部分完成或结果不明时批量队列停止，界面显示需要核对的路径。
- **预览与编辑：** 以 API 返回的 `kind`、`mime`、`preview` 和 `editable` 为准。保留服务端文本硬上限、手动以文本打开的 `asText` 约定和保存时的 `version` 检查。网页加载阈值和预览上限不属于服务端访问控制。把文件内容视为不可信数据，HTML、SVG、Markdown 仍以源码处理。切换 Monaco 语言模式不应改写正文或触发保存。
- **设置：** `config/config.yml` 相对于可执行文件，环境变量覆盖 YAML 且不写回。启动参数保存后重启生效，文件偏好即时生效；部分更新中省略字段与明确传 `maxBytes: null` 的含义不同。主题和工具栏布局保存在浏览器，服务端布局仅作为没有本地选择时的默认值。 文件根目录、网页资源目录和监听地址在网页中只读，服务端 PATCH 会拒绝显式提交，包括 null 和混合请求。
- **异步状态：** 沿用 `useWorkspaceSession.ts` 的会话代次和 `useDirectoryListing.ts` 的请求顺序与取消机制，避免过期响应覆盖新目录或会话。新快照替换列表数组，续页只追加，以便勾选与拖动共用增量路径索引。归档状态查询和下载是两个阶段；保持任务归属、配额、临时文件清理和单次下载语义，不把「停止跟踪」当作取消服务端任务。 目录选择器按需续页并响应关闭及折叠取消。归档下载请求交给浏览器后查询任务状态，确认单次下载链接已消费后更新通知。

## 开发与验证

工具链为 Linux、Rust 1.90+、Node.js 24（至少 24.12.0）与 pnpm 12.23.0。以下命令在仓库根目录执行；本机联调按 README 启动，Vite 代理 `/api` 到 `127.0.0.1:8080`。

```sh
pnpm install --frozen-lockfile
pnpm test
pnpm build
cargo fmt --all --check --manifest-path src-api/Cargo.toml
cargo test --locked --manifest-path src-api/Cargo.toml
```

- 前端沿用 Vue `<script setup lang="ts">`、严格 TypeScript、两空格缩进和无分号风格。纯逻辑和请求编排的回归测试与源文件放在 `src/*.test.mjs`，使用 `node:test`；`pnpm build` 包含 `pnpm typecheck` 所做的类型检查。改动菜单、对话框或编辑器时，还应手工检查相关交互。
- Rust 代码用 `rustfmt`。HTTP 行为回归放在 [`src-api/tests/api.rs`](src-api/tests/api.rs)，配置、归档等模块的细节在相应单元测试中覆盖。使用临时目录和测试令牌，不要碰实例数据。跨端改动运行两端测试。
- 改动部署、默认值或用户可见行为时，同步更新 README，并对照 `Dockerfile`、Compose 样例和运行时配置。不要提交实例的 `data/`、`config/`、`.env` 或令牌，也不要提交 `dist/`、`node_modules/` 或 Cargo 构建产物。
- 浏览器交互回归通过 pnpm run test:browser 单独运行，使用锁定的 Playwright 和 Chromium 依赖。
