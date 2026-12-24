<script>
  import { onMount } from 'svelte';
  export let selectOfflineProfile = () => {};
  export let disabled = false;
  let offlineUsername = '';
  $: validUsername = /^[A-Za-z0-9_]{3,16}$/.test(offlineUsername);
  onMount(() => {
    try { offlineUsername = localStorage.getItem('minecraft-offline-username') || ''; } catch {}
  });
</script>

<form class="offline-profile" on:submit|preventDefault={() => {
  if (!disabled && validUsername) selectOfflineProfile(offlineUsername);
}}>
  <h5>Offline (unauthenticated)</h5>
  <p>Only servers configured to allow unauthenticated players accept offline profiles.</p>
  <label>
    Offline username
    <input bind:value={offlineUsername} disabled={disabled} autocomplete="off" spellcheck="false" maxlength="16" placeholder="LocalPlayer" />
  </label>
  <small>3–16 letters, numbers or underscores.</small>
  <button type="submit" disabled={disabled || !validUsername}>Use offline profile</button>
</form>

<style>
  .offline-profile { margin-top: 1rem; padding: 1rem; border: 1px solid #454553; border-radius: 8px; text-align: left; }
  h5 { margin: 0 0 .5rem; font-size: .95rem; }
  p, small { color: #aaaab8; font-size: .8rem; line-height: 1.5; }
  p { margin: 0 0 .75rem; }
  label { display: flex; flex-direction: column; gap: .4rem; font-size: .85rem; }
  input { width: 100%; box-sizing: border-box; border: 1px solid #555567; border-radius: 5px; padding: .6rem; background: #242430; color: #f2f2f5; }
  small { display: block; margin-top: .35rem; }
  button { margin-top: .7rem; border: 1px solid #66667c; border-radius: 5px; padding: .6rem .8rem; background: #363646; color: #f2f2f5; cursor: pointer; }
  button:disabled, input:disabled { opacity: .5; cursor: not-allowed; }
</style>
