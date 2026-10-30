import js from '@eslint/js'
import globals from 'globals'
import tseslint from 'typescript-eslint'
import reactHooks from 'eslint-plugin-react-hooks'
import jsxA11y from 'eslint-plugin-jsx-a11y'

/** `from` must not import the other app, by package name or by path. */
const boundary = (from, other) => ({
  files: [`${from}/**/*.{ts,tsx}`],
  rules: {
    'no-restricted-imports': ['error', {
      patterns: [
        { group: [`@kow/${other}`, `@kow/${other}/*`, `**/apps/${other}/**`, `**/${other}/src/**`], message: `${from} must not import apps/${other}.` },
        { group: ['@kow/shared/*', '!@kow/shared/styles.css', '**/packages/shared/**', '**/shared/src/**'], message: 'Import from the @kow/shared barrel, not from a file under it.' },
      ],
    }],
  },
})

export default tseslint.config(
  { ignores: ['**/dist', 'packages/shared/src/api/schema.d.ts'] },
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
  // The package graph is the boundary: shared is reached through its barrel, and neither app nor
  // shared reaches into another workspace. Each app refuses the other by name and by path.
  boundary('apps/app', 'admin'),
  boundary('apps/admin', 'app'),
  {
    files: ['packages/shared/**/*.{ts,tsx}'],
    rules: {
      'no-restricted-imports': ['error', {
        patterns: [{ group: ['@kow/app', '@kow/admin', '**/apps/**', '**/admin/src/**', '**/app/src/**'], message: 'shared must not depend on an app.' }],
      }],
    },
  },
)
