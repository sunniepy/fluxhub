/** 构建时由 vite.config.ts 从单一来源 VERSION（同步后的 package.json）注入，避免前端再硬编码版本。 */
declare const __APP_VERSION__: string;
