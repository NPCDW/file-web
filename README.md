# file-web

在浏览器中管理 Linux 服务器上的指定目录。前端使用 Vue 3 和本地打包的 Monaco Editor，后端使用 Rust / Axum。

- 使用 Bearer Token 登录。浏览器随后使用有效期为 12 小时的 HttpOnly 会话；重启服务会结束已有会话。
- 支持浏览目录、查看详情、新建文件和目录、上传、下载、复制、移动、重命名与删除。目录删除会递归删除且**没有回收站**。创建、上传和重命名不会覆盖已存在的项目。
- 移动和复制时可以展开目录树选择目标，也可以直接输入路径，默认选中当前目录。遇到同名文件时可选择覆盖或加随机后缀；遇到同名文件夹时可合并，并选择覆盖其中的同名文件或为移入的同名文件加随机后缀。同目录操作不能覆盖自身；加随机后缀后，复制会保留两份，移动相当于改名。操作结束后可以跳转到目标目录或留在当前目录。
- 点击「批量操作」后，可勾选当前目录中的文件和文件夹，批量移动、复制、删除或打包下载。全选只包含当前筛选结果；点击「取消批量操作」会清空勾选。批量移动和复制在所有冲突确认后才开始；开始后允许部分成功，已完成的操作不会回滚。打包可选 ZIP 或 TAR.GZ，保留目录结构和空目录；包含链接、特殊文件或无法安全打包的文件名时不生成压缩包。
- 「上传文件」可一次选择多个文件；「上传文件夹」保留所选目录名和子目录结构，同名顶层项目已存在时停止，不合并。浏览器未提供的空目录不会上传，可用「新建文件夹」补建。上传上限仍按单个文件计算。
- 支持预览常见 UTF-8 文本/代码、图片以及浏览器可解码的音频和视频。HTML、SVG 和 Markdown 以源码文本预览，不执行其中的内容。预览和 Monaco 编辑器都支持全屏；未识别格式的普通文件可以从详情尝试「作为文本文件编辑」，只接受不含空字符的 UTF-8。
- 编辑器默认按文件名和后缀识别语言，也可在「语言模式」中搜索和切换 Monaco 自带的语言；切换不会修改正文。对于 Monaco 有内置格式化器的语言（如 JSON、CSS、HTML 和 JavaScript），可从编辑器右键菜单选择 `Format Document`，不会自动保存。
- 从文件列表打开文件时，优先编辑，其次预览，两者都不可用时显示详情。默认达到 **1 MiB（1,048,576 字节）**时，在对应的编辑或预览对话框内确认后才加载内容。文本始终受服务端 **16 MiB** 上限约束；超限仍可查看详情和下载，媒体和普通下载使用流式响应。
- 在「设置」中可切换跟随系统（默认）、浅色或深色主题，主题只保存在当前浏览器。
- 文件列表支持紧凑、列表和网格视图。工具栏切换只保存在当前浏览器；没有保存布局的浏览器使用「设置」中的默认文件列表布局（初始为紧凑）。默认布局、快捷目录、预览和编辑上限及自动加载阈值由服务端保存，同一实例的客户端共用，保存后无需重启。

批量下载在服务端的临时目录中生成压缩包，请为该目录预留可写空间。每次最多勾选 256 项，最多打包 10,000 个条目和 16 GiB 源文件，成品上限为 6 GiB。压缩包就绪后请在 15 分钟内下载，可下载一次，不支持断点续传。

## Docker Compose 部署

首次部署时，在仓库根目录准备专用数据目录和配置目录。以下命令使用默认容器 UID/GID `10001:10001`；如已自定义 UID/GID 或数据目录，请相应调整命令：

```sh
mkdir -p data config
sudo chown 10001:10001 data config
sudo chmod 0700 config
docker compose up -d
```

服务首次启动会在宿主机 `./config/config.yml` 中生成随机登录令牌。可在服务器上用 `sudo less config/config.yml` 查看 `token` 字段，无需预先创建 `.env`。配置目录必须允许容器用户写入；如从备份恢复 YAML，也应确保该文件归该用户所有，权限为 `0600`。不要把 `config/`、`.env` 或令牌提交到 Git。

应用默认只映射到服务器的 `127.0.0.1:8080`。在公网或内网使用时，请在同一台服务器上通过 **HTTPS 反向代理**转发到 `127.0.0.1:8080`，显式开启 Secure Cookie（在 YAML 中设置 `secure_cookies: true` 后重启服务，或将 `FILE_WEB_SECURE_COOKIE=true` 传入容器并重新创建容器），再打开 HTTPS 地址输入令牌。Caddy 的最简示例（替换为实际域名）：

```caddyfile
files.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

新配置默认关闭 Secure Cookie，本机测试可直接打开 `http://127.0.0.1:8080`。已有配置若显式开启，不会在升级时被覆盖。不要为了远程访问关闭 Secure Cookie 或直接暴露 HTTP；上传大文件时还需检查反向代理的大小和超时设置。

| Compose 变量 | 说明 |
| --- | --- |
| `FILE_WEB_DATA` | 要挂载的宿主机目录，默认 `./data`，请预先创建；使用绝对路径或以 `./` 开头的相对路径 |
| `FILE_WEB_UID` / `FILE_WEB_GID` | 容器内服务使用的 UID/GID，默认 `10001`；该用户必须能读写数据目录和配置目录 |
| `FILE_WEB_HOST_PORT` | 宿主机回环端口，默认 `8080` |
| `FILE_WEB_ROOT`、`FILE_WEB_UI`、`FILE_WEB_TOKEN`、`FILE_WEB_SECURE_COOKIE`、`FILE_WEB_UPLOAD_LIMIT` | 可选；仅在宿主机环境或 `.env` 中设置时传入容器，覆盖对应 YAML 字段。目录值必须是在容器内可用的路径。 |

容器内，默认 `root: data` 通过 `/app/data` 指向已有的 `/data` 挂载，默认 `web_root: dist` 指向 `/app/dist`。镜像固定注入 `FILE_WEB_BIND=0.0.0.0:8080`，因此容器内的 `bind` 字段被覆盖；调整宿主机端口请用 `FILE_WEB_HOST_PORT`。

**从 `.env` 迁移：** 升级时先准备配置目录并更新到支持 YAML 的镜像。已有的令牌、Secure Cookie 和上传上限变量可以继续使用，服务不会把它们写进 YAML。要改由 YAML 管理，先在 `config/config.yml` 中设置想保留的值；对于令牌，可写入原令牌，或改用文件中首次生成的新令牌。然后从 `.env` 移除相应覆盖项（不要只留空值），在启动 Compose 的 shell 中取消这些变量，并执行 `docker compose up -d --force-recreate file-web` 使环境变更生效。诸如 `FILE_WEB_DATA` 的 Compose 变量可以继续留在 `.env` 中。

**请只挂载专用数据目录，并定期备份。** 一枚令牌拥有目录的完整管理权限。不要挂载 `/`、系统配置目录、Docker Socket、凭据或其他服务的私有数据。服务不跟随符号链接；允许查看链接自身的详情、移动、重命名或删除链接，但不能读取链接目标或复制链接。仅使用可表示为 UTF-8 且不含反斜杠的文件名。不要在管理目录内嵌套绑定挂载或放入指向其他敏感数据的硬链接，也不要让不受信任的本机用户修改该目录或前端资产目录。

## 服务配置

配置文件是**可执行文件所在目录**下的 `config/config.yml`，而不是相对于启动时的工作目录。文件不存在时，服务首次启动会生成以下默认配置：

| YAML 字段 | 默认值 | 环境变量覆盖 |
| --- | --- | --- |
| `bind` | `127.0.0.1:8080` | `FILE_WEB_BIND` |
| `root` | `data` | `FILE_WEB_ROOT` |
| `web_root` | `dist` | `FILE_WEB_UI` |
| `token` | 安全随机生成，首次登录请从配置文件查看 | `FILE_WEB_TOKEN` |
| `secure_cookies` | `false` | `FILE_WEB_SECURE_COOKIE` |
| `upload_limit` | `1073741824`（单个文件的上传上限，1 GiB） | `FILE_WEB_UPLOAD_LIMIT` |
| `preferences` | `{maxBytes: null, autoBytes: 1048576, shortcuts: [], layout: compact}`（大小单位为字节，`null` 表示不额外限制预览和编辑） | 无 |

YAML 中 `root`、`web_root` 的相对路径均以可执行文件所在目录为基准。内置默认 `data` 目录会自动创建；用 `FILE_WEB_ROOT` 覆盖时，必须指定已存在的绝对路径。`FILE_WEB_UI` 的相对路径仍从进程工作目录解析。管理目录、前端资源和含令牌的配置应分别存放，别把配置放在被管理或对外提供的目录中。

在「设置」页保存管理目录、令牌等运行参数后，需要重启服务才会生效；令牌可以替换但不会在界面回显，新令牌须为 32–512 个无空格的可打印 ASCII 字符。显式设置的环境变量优先于 YAML，不会写入 YAML，对应设置项会锁定。文件偏好由服务端保存，修改后即时生效。

## 本地开发

需要 Linux、Rust 1.90+、Node.js 24（至少 24.12）和 pnpm 12.23.0。在仓库根目录运行：

```sh
pnpm install --frozen-lockfile
mkdir -p data
FILE_WEB_ROOT="$PWD/data" FILE_WEB_UI="$PWD/dist" \
  cargo run --locked --manifest-path src-api/Cargo.toml
```

从后端生成的配置文件查看 `token`（默认 Cargo 构建目录下通常是 `src-api/target/debug/config/config.yml`）。若旧配置显式开启了 Secure Cookie，可在本机开发时用 `FILE_WEB_SECURE_COOKIE=false` 覆盖。另开一个终端运行 `pnpm dev`，打开 Vite 显示的地址（默认 `http://127.0.0.1:5173`）；Vite 会代理 `/api` 到 `127.0.0.1:8080`。

也可先运行 `pnpm build`，再用上面的命令启动后端，直接访问 `http://127.0.0.1:8080`。若不设置 `FILE_WEB_UI`，默认查找的是**可执行文件旁**的 `dist`，不是仓库根目录的 `dist`；也可以在 YAML 的 `web_root` 中写入构建产物的绝对路径或相对于可执行文件目录的路径，并去掉启动命令中的 `FILE_WEB_UI`。

```sh
cargo test --locked --manifest-path src-api/Cargo.toml
pnpm build
```

API 客户端可直接使用 `Authorization: Bearer <token>` 访问普通文件接口。归档任务必须先通过 `/api/login` 建立会话，再使用同一会话查询和下载。文件写入、创建归档任务及登录/退出请求都必须带上 `X-File-Web: 1`，服务不为跨域请求启用 CORS。
