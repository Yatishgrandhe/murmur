// Lints the app's own UI scripts (ui/*.js). They are plain browser scripts loaded by the Tauri
// windows, so a misspelled or deleted function only fails at runtime, in the user's setup window.
// `no-undef` catches that at test time.
import globals from 'globals';

export default [
  {
    files: ['ui/**/*.js'],
    languageOptions: {
      ecmaVersion: 2023,
      sourceType: 'script',
      globals: { ...globals.browser },
    },
    rules: {
      'no-undef': 'error',
      'no-unused-vars': ['warn', { args: 'none', caughtErrors: 'none' }],
    },
  },
  {
    files: ['tests/**/*.mjs', 'eslint.config.mjs'],
    languageOptions: { ecmaVersion: 2023, sourceType: 'module', globals: { ...globals.node } },
  },
];
