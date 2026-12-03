import js from '@eslint/js'
import globals from 'globals'
import tseslint from 'typescript-eslint'
import reactHooks from 'eslint-plugin-react-hooks'
import jsxA11y from 'eslint-plugin-jsx-a11y'

const sharedBarrel = {
  group: ['@kow/shared/*', '!@kow/shared/styles.css', '**/packages/shared/**', '**/shared/src/**'],
  message: 'Import from the @kow/shared barrel, not from a file under it.',
}

export default tseslint.config(
  { ignores: ['**/dist', 'packages/shared/src/api/schema.d.ts', 'e2e/.state', 'playwright-report', '.claude'] },
  {
    files: ['**/*.{ts,tsx}'],
    extends: [
      js.configs.recommended,
      ...tseslint.configs.recommended,
      reactHooks.configs.flat.recommended,
      jsxA11y.flatConfigs.recommended,
    ],
    languageOptions: { globals: globals.browser },
  },
  // shared is reached through its barrel, and shared never reaches an app.
  // Viewer code reaches the admin folder only through the dynamic import() in adminChunk.ts: a static
  // import would put the portal in the main bundle, so a viewer would download it.
  {
    files: ['apps/app/src/**/*.{ts,tsx}'],
    ignores: ['apps/app/src/admin/**'],
    rules: {
      'no-restricted-imports': ['error', {
        patterns: [
          { group: ['**/admin', '**/admin/**', './admin', './admin/**', '@kow/admin', '@kow/admin/*'], message: 'Load the admin folder only through adminChunk.ts (dynamic import), so it stays in its own chunk.' },
          sharedBarrel,
        ],
      }],
    },
  },
  {
    files: ['apps/app/src/admin/**/*.{ts,tsx}'],
    rules: { 'no-restricted-imports': ['error', { patterns: [sharedBarrel] }] },
  },
  {
    files: ['packages/shared/**/*.{ts,tsx}'],
    rules: {
      'no-restricted-imports': ['error', {
        patterns: [{ group: ['@kow/app', '@kow/admin', '**/apps/**', '**/app/src/**'], message: 'shared must not depend on an app.' }],
      }],
    },
  },
  // The browser suite runs in Node (the setup and the helpers); its page callbacks are strings or small functions.
  {
    files: ['e2e/**/*.ts', 'playwright.config.ts'],
    languageOptions: { globals: { ...globals.node, ...globals.browser } },
    // Playwright fixtures must destructure their arguments, and their `use` callback is not a React hook.
    rules: { 'no-empty-pattern': 'off', 'react-hooks/rules-of-hooks': 'off' },
  },
)
