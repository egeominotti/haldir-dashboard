import { mount } from 'svelte';
import App from './App.svelte';
import './app.css';
import { fleet } from './lib/store.svelte';

const target = document.getElementById('app');
if (target) mount(App, { target });
void fleet.open();
