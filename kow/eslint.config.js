import js from '@eslint/js'
import globals from 'globals'
import tseslint from 'typescript-eslint'
import reactHooks from 'eslint-plugin-react-hooks'
import jsxA11y from 'eslint-plugin-jsx-a11y'

const sharedBarrel = {
  group: ['@kow/shared/*', '!@kow/shared/styles.css', '**/packages/shared/**', '**/shared/src/**'],
  message: 'Import from the @kow/shared barrel, not from a file under it.',
}

/** Files under `dir` must not import `banned`, by package name or by path. (This rule looks at import
    declarations only, so a dynamic `import()` of a banned name is still allowed.) */
const boundary = (dir, banned, message) => ({
  files: [`${dir}/**/*.{ts,tsx}`],
  rules: { 'no-restricted-imports': ['error', { patterns: [{ group: banned, message }, sharedBarrel] }] },
})

export default tseslint.config(
  { ignores: ['**/dist', 'packages/shared/src/api/schema.d.ts', 'e2e/.state', 'playwright-report'] },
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
  // The package graph is the boundary: shared is reached through its barrel, and neither the app nor
  // shared reaches into another workspace. The app reaches admin only through a dynamic import() (a
  // static import would put the portal in the app's main bundle); admin never reaches the app.
  boundary(
    'apps/app',
    ['@kow/admin', '@kow/admin/*', '**/packages/admin/**', '**/admin/src/**'],
    'apps/app loads @kow/admin with a dynamic import(), so the admin code stays in its own chunk.',
  ),
  boundary(
    'packages/admin',
    ['@kow/app', '@kow/app/*', '**/apps/app/**', '**/app/src/**'],
    'packages/admin must not import apps/app.',
  ),
  {
    files: ['packages/shared/**/*.{ts,tsx}'],
    rules: {
      'no-restricted-imports': ['error', {
        patterns: [{ group: ['@kow/app', '@kow/admin', '**/apps/**', '**/admin/src/**', '**/app/src/**'], message: 'shared must not depend on an app.' }],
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
