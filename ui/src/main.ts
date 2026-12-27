import { mount } from 'svelte';
import App from './App.svelte';
import './app.css';
import { fleet, view } from './lib/store.svelte';

if (!location.hash.startsWith('#code=')) view.follow();
const target = document.getElementById('app');
if (target) mount(App, { target });
void fleet.open();
