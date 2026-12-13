import { register, init } from 'svelte-i18n';

register('en', () => import('./i18n/en.json'));
register('de', () => import('./i18n/de.json'));

const savedLocale = typeof window !== 'undefined' ? localStorage.getItem('app_lang') : null;

init({
    fallbackLocale: 'en',
    initialLocale: savedLocale || 'de',
});