import {SeloClient} from 'file:///app/share/selo-app/bus.js';

const client = new SeloClient({});
if ((await client.listDevices()).length || (await client.listTransfers()).length)
    throw new Error('Expected a clean profile');
await client.setDeviceName('Selo integration test');
if ((await client.getProperties()).deviceName !== 'Selo integration test')
    throw new Error('Could not update the host daemon');
await client.setServiceEnabled(false);
const status = await client.getServiceStatus();
if (!status.disabled || !status.installed)
    throw new Error('Host service preference was not saved');
await client.setServiceEnabled(true);
if ((await client.getServiceStatus()).disabled)
    throw new Error('Host service was not enabled');
await client.setGnomeInstalled(true);
if (!await client.gnomeInstalled())
    throw new Error('GNOME extensions were not linked');
await client.setGnomeInstalled(false);
if (await client.gnomeInstalled())
    throw new Error('GNOME extensions were not removed');
await client.setGnomeInstalled(true);
