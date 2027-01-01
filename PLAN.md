# file-web 审查问题修复计划 v1

## 目标、基线与分工

按 P0 → P1 → P2 → P3 顺序修复上次审查的九项问题并完成结构整理、文档和回归测试。原第 8 项按用户要求改为文件根目录、网页资源目录和监听地址在网页中只读，由 YAML 或环境变量配置。

- 仓库为 /workspace，基线提交为 021de5c01724cac73616b7d235065cd0793d90c2。规划前 git status --short --untracked-files=all、git diff、git diff --cached 均为空，原先没有 PLAN.md。执行时保留获批计划原文及后续用户改动。
- executor 使用用户指定的 dafeiyu/gpt-6.2-sol，思考强度 xhigh，独立上下文执行和测试。reviewer 继承主会话模型及思考强度，独立只读复审全部变更和证据。主会话在用户确认后按顺序派发，阻塞项修复后再次复审，明确通过后交付。
- 遵循 AGENTS.md 的单用户桌面定位、目录文件描述符访问、写锁边界、会话代次、请求取消、冲突确认、批量逐项报告和归档单次下载约定。验证使用临时实例、测试令牌和临时数据。

## P0 文件操作正确性

1. **全选与批量操作（第 1 项）**。在 src/workspaceSelection.ts、useWorkspace.ts、useFileOperations.ts、useArchive.ts、useEntryDrag.ts 和 App.vue 中统一选择变更与异步全选的失效条件。手动勾选、取消、框选等操作优先，全选未结束时禁用批量写入、打包和批量拖动，操作入口同步校验。验收使用 203 项延迟分页，选中两项后开始全选并取消其中一项，续页返回后仅保留另一项，删除确认名单准确。覆盖清空、切目录、请求失败和正常全选。

2. **文本保存元数据（第 2 项）**。在 src-api/src/files.rs 和 files/staging.rs 等文件中，单链接保存通过原文件和暂存文件描述符保留 UID、GID、基本权限、访问 ACL 及 user.* 扩展属性，处理目标目录默认 ACL 的影响。必要元数据无法保留时在替换前明确报错并清理暂存。保留版本复核、原子替换和多硬链接原位更新语义。验收比较保存前后正文、版本、权限、属主、组、ACL 和 user.comment，覆盖继承 ACL、复制属性失败、版本冲突和硬链接别名。

3. **写入结果与错误反馈（第 3 项）**。核对 src-api/src/error.rs、routes.rs、files.rs、files/staging.rs、files/move_source.rs 中创建、上传、文本保存、复制、移动、删除的提交边界。保留现有 error 文本，补充可机读的业务错误码和写入结果，区分提交前失败、已发布但同步或后续检查异常、部分完成及结果不明。src/api.ts、workspaceBatch.ts、workspaceTransfer.ts、folderUpload.ts、useUploads.ts、useFileOperations.ts、useFileContent.ts 和结果界面统一处理，兼容旧响应。异常提交提示核对实际路径，部分完成或结果不明时停止后续写入，列出未执行项并刷新相关状态。验收通过可控故障覆盖重命名成功后同步失败、跨盘移动源清理失败、删除部分完成、网络中断和普通冲突，检查磁盘实际状态、响应、逐项计数、队列和重试行为。

## P1 编辑、排序与只读设置

4. **Monaco 初始化（第 4 项）**。调整 src/components/CodeEditor.vue、src/editorLanguages.ts 及相关模块声明，在首次创建编辑器前注册必要的编辑器功能，按需加载基础语言和对应语言服务。验收冷启动首次打开 JSON 后右键即可格式化，JS、TS、CSS、HTML 的模型语言与选择一致，验证对应格式化和 Python、Rust、纯文本模式。快速切换和重新打开时检查 worker、控制台、正文、BOM、混合换行及保存状态。

5. **排序与拖动（第 5 项）**。调整 src/App.vue、useDirectoryListing.ts、workspaceSelection.ts、useEntryDrag.ts、useMarqueeSelection.ts 和 useFileOperations.ts。用稳定事件路径判断空白点击，排序后协调新分页快照与已选项目，拖动前核对完整选择及目标，等待时避免误触框选或提交部分选择。验收列表和网格中点击排序图标及按钮边缘均保留选择，203 项全选后重排可完整拖动，过期游标、缺失项和取消拖动可恢复。

6. **三个启动字段只读（第 8 项）**。在 src/components/WorkspaceSettings.vue 中保留三个值和配置来源提示，调整 src/api.ts、useWorkspaceSettings.ts 的可写类型和提交逻辑。在 src-api/src/config.rs、routes.rs 拒绝 PATCH /api/settings 中显式提交的 root、webRoot、bind，混合请求整体拒绝。验收 GET 正常显示，网页只读，单独、混合及显式 null 请求均返回明确的 4xx 且配置文件内容一致。验证 YAML、环境覆盖、重启、令牌、Secure Cookie、上传上限、快捷目录和偏好保存，覆盖 maxBytes 省略与 null。

## P2 归档与大目录

7. **失败归档配额（第 6 项）**。在 src-api/src/archives.rs 中仅将准备中和就绪任务计入会话与全局活动配额，失败记录实行独立的有界保留和清理，保留有效期内的查询、同请求编号去重与会话归属。验收连续四次失败后可立即打包正常目录，活动任务、并发和磁盘配额仍有效，过期记录和暂存空间可回收。

8. **下载后的任务状态（第 7 项）**。在 src/useArchive.ts 和归档通知组件中，浏览器接管下载后通过状态接口核对链接是否已消费。验收实际下载一次后旧链接失效、通知更新、可立即新建任务。覆盖浏览器未发出下载、网络异常、过期、关闭通知和旧响应晚到，保留可用链接的重试能力，避免重复发起下载。

9. **目录选择器和扫描取消（第 9 项）**。调整 src/api.ts、components/DirectoryPicker.vue、virtualList.ts 和相关组合函数，目录树按需续页并复用虚拟列表计算，支持展开、折叠、定位当前路径、手输、重试及过期恢复。src-api/src/routes.rs、files/listing.rs 将已取消请求的信号传递到阻塞扫描，等待及遍历阶段及时退出，保留快照上限、排序和游标重试语义。验收 2,000 个子目录首次仅请求必要页，渲染量受视口约束，末页可选，快速切换、关闭或筛选时过期请求及时停止且结果正确。

## P3 结构、文档与回归

10. 从 src/App.vue 拆出文件列表和相关对话框组件，集中管理已有工作区状态。将 src-api/src/files.rs 中的文本读写与传输发布职责拆入 files/ 子模块。统一 src/files.ts、folderUpload.ts 等处的路径校验、UTF-8 长度、层级与保留名称规则，保留各入口的根路径语义。按需更新 README.md 和 AGENTS.md 中受影响的行为说明及源码导航，对照 Dockerfile、docker-compose.yml 和运行配置。验收新建、重命名、上传、选择、复制移动、菜单、弹窗焦点和编辑器流程，覆盖边界路径和已有数据。

11. 各步骤同步补充 src/*.test.mjs、src-api/tests/api.rs、配置、归档和文件模块测试。增加可重复运行的 Chromium 浏览器回归入口，按需更新 package.json 和 pnpm-lock.yaml，浏览器测试单独运行。覆盖前述分页选择、排序拖动、编辑器冷启动、设置只读、归档下载、目录树，以及写入结果提示。使用生产构建和临时后端，检查真实交互、请求次数、DOM 数量和页面错误，记录手工核验结果。

## 验证和交付

在仓库根目录运行以下命令，新增的 test:browser 脚本及浏览器准备步骤写入 README.md。

```sh
pnpm install --frozen-lockfile
pnpm test
pnpm build
cargo fmt --all --check --manifest-path src-api/Cargo.toml
cargo test --locked --manifest-path src-api/Cargo.toml
cargo build --locked --manifest-path src-api/Cargo.toml
pnpm run test:browser
git diff --check
```

executor 按项返回修改文件、验证证据、命令、退出状态、关键输出和环境限制。主会话核验差异，reviewer 对照基线审查工作区、暂存区及新增文件，逐项确认验收标准与测试覆盖。交付时汇总复审轮次、结果和遗留限制。
