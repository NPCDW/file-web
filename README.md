# file-web

file-web 是一个自托管的 Linux 文件管理器。通过浏览器管理服务器上的一个指定目录，批量上传、复制、移动或打包下载文件，也可以直接预览和编辑文本。前端使用 Vue 3 和本地打包的 Monaco Editor，后端使用 Rust 和 Axum。

一枚令牌拥有管理目录的全部操作权限。**目录删除会递归执行，没有回收站。**

## Docker Compose 快速部署

需要 Linux、Docker 和 Docker Compose。仓库提供的 [`docker-compose.yml`](docker-compose.yml) 使用 `npcdw/file-web:latest`；如需固定版本，可将 `image` 改为已发布的具体标签。

1. **先删除或替换 Compose 文件 `environment` 下的 `FILE_WEB_TOKEN=your-password,>32` 这一行。** 它会覆盖配置文件中的令牌，删除可使用服务自动生成的令牌，替换需要32位的密码。
2. 在 Compose 文件所在目录准备数据和配置目录，再启动服务。以下命令使用默认容器 UID/GID `10001:10001`；如果使用自定义用户或数据目录，请相应调整。

   ```sh
   mkdir -p data config
   sudo chown 10001:10001 data config
   sudo chmod 0700 config
   docker compose up -d
   ```

3. 在服务器上用 `sudo less config/config.yml` 查看首次生成的 `token` 字段。本机测试可打开 `http://127.0.0.1:8080` 并输入令牌。配置目录必须可由容器用户写入；从备份恢复 `config.yml` 时，确保文件归该用户所有，权限为 `0600`。

### 通过 HTTPS 访问

Compose 默认只把端口映射到宿主机的 `127.0.0.1:8080`。需要从另一台设备访问时，在宿主机上配置 **HTTPS 反向代理**，并在 `config/config.yml` 中设置 `secure_cookies: true` 后运行 `docker compose restart file-web`。不要将应用的 HTTP 端口直接暴露到网络。Caddy 示例（替换为实际域名）：

```caddyfile
files.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

使用 HTTPS 地址登录。传输大文件时，也要检查代理的请求大小和超时设置。若在 Compose 中显式设置了 `FILE_WEB_SECURE_COOKIE`，应修改或移除该覆盖项并重新创建容器，仅重启不会更新容器环境。

### Compose 参数

| 变量 | 用途 |
| --- | --- |
| `FILE_WEB_DATA` | 宿主机数据目录，默认 `./data`；请预先创建，使用绝对路径或以 `./` 开头的相对路径。 |
| `FILE_WEB_UID` / `FILE_WEB_GID` | 容器进程的 UID/GID，默认均为 `10001`；该用户需要读写数据目录和配置目录。 |
| `FILE_WEB_HOST_PORT` | 宿主机回环端口，默认 `8080`；修改后也要更新反向代理的上游端口。 |

上述变量可以在启动 Compose 的 shell 或 `.env` 中设置。Compose 将数据挂载到 `/data`，通过 `FILE_WEB_ROOT=/data` 指定容器内的管理目录；镜像将 `FILE_WEB_BIND` 设为 `0.0.0.0:8080`，默认从 `/app/dist` 提供前端。其他服务环境变量必须在 Compose 的 `environment` 中显式传入；只写进 `.env` 不会传给容器。修改容器环境后请运行 `docker compose up -d --force-recreate file-web`。

## 文件工作区

- **浏览和管理：** 通过目录、面包屑、快捷目录或手输路径导航，可按名称筛选当前目录和排序。支持查看详情、新建、重命名、上传、下载和删除。空目录的文件列表中可直接新建文件夹或文件。新建、上传和重命名不会覆盖同名项目。
- **移动和复制：** 在目录树选择目标或输入已有目录，单项操作也可改目标名。同名文件可覆盖或加随机后缀；同名目录可加随机后缀，也可合并并选择如何处理内部同名文件。不能覆盖源项目自身。批量操作会先确认所有待处理的冲突再开始写入，已完成的项目不会因后续失败而回滚。
- **批量与上传：** 进入「批量操作」后，可勾选项目移动、复制、删除或打包下载；全选仅针对当前筛选结果。可上传多个文件，也可在支持目录选择的浏览器中上传整个文件夹。同名顶层目录已存在时不会合并；浏览器没有提供的空目录需要手动补建。上传上限按单个文件计算。
- **预览和编辑：** 点击文件名时优先编辑，其次预览，否则打开详情。支持常见 UTF-8 文本、图片及浏览器可解码的音视频；HTML、SVG 和 Markdown 按源码查看，不渲染为网页。未识别的普通文件可从详情尝试「作为文本文件编辑」，须为不含空字符的 UTF-8。预览和编辑均可铺满窗口；默认对 **1 MiB 及以上**的文件，网页会先确认再加载，文本还有 **16 MiB** 服务端硬上限。超出预览或编辑限制的普通文件仍可下载。
- **Monaco 编辑器：** 默认按文件名识别语言，也可在「语言模式」中搜索和切换。JSON、CSS、HTML、JavaScript 等有内置格式化器的语言可通过右键菜单 `Format Document` 格式化。切换语言不修改正文，格式化后仍需手动保存。
- **外观和偏好：** 主题可选跟随系统、浅色或深色，保存在当前浏览器。工具栏选定的紧凑、列表或网格视图也保存在当前浏览器；未做本地选择时使用服务端的默认布局。快捷目录、默认布局和网页加载限制由同一实例共享，修改后无需重启。

### 打包下载

文件夹可从「更多操作」菜单选择「打包下载」，无需开启批量操作。单独打包 `项目/资料` 时，包内保留 `资料/`，去掉上层的 `项目/`。选择多项时，保留最近的共同父目录作为包内最外层，只归档所选项目。例如，同时打包 `项目/资料/工作` 和 `项目/资料/学习`，包内是 `资料/工作/` 和 `资料/学习/`，不包含 `项目/` 或未勾选的同级项目。若共同父目录就是服务的管理根目录，则不额外添加目录。

ZIP 和 TAR.GZ 均保留空目录。不支持打包符号链接、拥有多个硬链接的文件、特殊文件或无法安全打包的文件名。每次**打包**最多选择 256 项，遍历后的总条目最多 10,000 个，源文件总大小最多 16 GiB，压缩包最多 6 GiB。这不是普通勾选或批量移动、复制、删除的数量上限。

压缩包在服务端临时目录生成，请留出可写空间。就绪后请在 15 分钟内开始下载。服务端接受下载请求后，该压缩包即不可再次下载；若下载中断，需要重新打包。

## 服务配置

配置文件位于**可执行文件所在目录**的 `config/config.yml`，与启动时的工作目录无关。首次启动时如果文件不存在，服务会生成默认配置和随机令牌。环境变量优先于 YAML，不会写回文件，对应的网页设置项会被锁定。

| YAML 字段 | 默认值或用途 | 服务环境变量 |
| --- | --- | --- |
| `bind` | `127.0.0.1:8080` | `FILE_WEB_BIND` |
| `root` | `data`，管理目录 | `FILE_WEB_ROOT` |
| `web_root` | `dist`，前端静态资源目录 | `FILE_WEB_UI` |
| `token` | 随机生成；自定义令牌须为 32–512 个不含空格的可打印 ASCII 字符 | `FILE_WEB_TOKEN` |
| `secure_cookies` | `false`；通过 HTTPS 访问时设为 `true` | `FILE_WEB_SECURE_COOKIE` |
| `upload_limit` | `1073741824`，单个文件的上传上限（1 GiB） | `FILE_WEB_UPLOAD_LIMIT` |
| `preferences` | `{maxBytes: null, autoBytes: 1048576, shortcuts: [], layout: compact}`；大小以字节计，`maxBytes: null` 表示不额外限制网页预览和编辑，`autoBytes` 是网页确认加载的阈值 | 无 |

- YAML 中的 `root` 和 `web_root` 相对于可执行文件所在目录解析。默认 `data` 目录自动创建；若设置 `FILE_WEB_ROOT`，请选择已存在的绝对路径。相对的 `FILE_WEB_UI` 则从进程的工作目录解析。
- 在网页「设置」中保存启动参数（例如令牌）后，需要重启服务；新令牌不会在界面回显。文件偏好无需重启，已打开的其他页面可刷新以加载新的偏好。偏好中的大小限制只用于网页，不限制直接调用 API；服务端仍独立执行文本 16 MiB 上限。
- 管理目录、前端静态资源和实例配置应分别存放。不要挂载系统目录、Docker Socket、其他服务的私有数据或凭据，也不要在管理目录内放置指向敏感文件的硬链接或嵌套挂载。服务不会跟随符号链接；可查看链接本身的详情、移动、重命名或删除链接，但不能读取目标或复制链接。请使用可表示为 UTF-8 且不含反斜杠的文件名，并限制不受信任的本机用户对数据和前端资产目录的写权限。
- 不要将 `config/`、`.env` 或令牌提交到 Git。如果原本通过容器环境传入令牌、上传上限等设置，改用 YAML 前先保存想保留的值，再移除对应的环境覆盖并重新创建容器。不要用空值代替移除。已有 `config.yml` 缺少 `token` 时不会补生成。

## 本地开发

需要 Linux、Rust 1.90+、Node.js 24（至少 24.12.0）和 pnpm 12.23.0。在仓库根目录启动后端：

```sh
pnpm install --frozen-lockfile
mkdir -p data
FILE_WEB_BIND=127.0.0.1:8080 FILE_WEB_SECURE_COOKIE=false \
  FILE_WEB_ROOT="$PWD/data" FILE_WEB_UI="$PWD/dist" \
  cargo run --locked --manifest-path src-api/Cargo.toml
```

首次启动后，从 `src-api/target/debug/config/config.yml` 读取令牌；若自定义了 Cargo 构建目录，配置仍位于可执行文件旁。另开一个终端运行 `pnpm dev --host 127.0.0.1`，打开 Vite 显示的地址（通常为 `http://127.0.0.1:5173`）。Vite 将 `/api` 代理到 `127.0.0.1:8080`。本地开发服务不要直接暴露到网络。

如需验证生产构建，先运行 `pnpm build` 生成 `dist/`，再使用上述后端命令并直接访问 `http://127.0.0.1:8080`，无需运行 Vite。若省略 `FILE_WEB_UI`，默认寻找的是可执行文件旁的 `dist/`，不是仓库根目录的 `dist/`。

```sh
pnpm test
pnpm build
cargo test --locked --manifest-path src-api/Cargo.toml
```

维护约定与源码导航见 [`AGENTS.md`](AGENTS.md)。

## API 认证

浏览器用令牌登录后，通过有效期为 12 小时的 HttpOnly Cookie 保持会话；重启服务后需要重新登录。API 客户端可用 `Authorization: Bearer <token>` 调用普通文件接口。归档任务须先通过 `POST /api/login` 用令牌换取 Cookie，并用同一会话创建、查询和下载。

`/api` 的非安全 HTTP 方法（如 `POST`、`PUT`、`PATCH`、`DELETE`）须携带 `X-File-Web: 1`，包括登录、退出与移动/复制冲突检查。服务未启用跨域 CORS。

## 许可证

[MIT](LICENSE)
