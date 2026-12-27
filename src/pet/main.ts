import { mount } from 'svelte';
import PetApp from './PetApp.svelte';

const target = document.getElementById('app');
if (!target) throw new Error('missing #app');
mount(PetApp, { target });
