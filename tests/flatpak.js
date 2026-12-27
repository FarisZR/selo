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
await client.ensureDesktop('XFCE');
if (await client.integrationInstalled('Gnome'))
    throw new Error('An unknown desktop enabled the GNOME extension');
await client.ensureDesktop('ubuntu:GNOME');
for (const desktop of ['Gnome', 'Kde']) {
    if (!await client.integrationInstalled(desktop))
        throw new Error(`${desktop} integration was not linked`);
    await client.setIntegrationInstalled(desktop, false);
    await client.ensureDesktop(desktop);
    if (await client.integrationInstalled(desktop))
        throw new Error(`${desktop} integration did not stay off`);
    await client.setIntegrationInstalled(desktop, true);
}
if (!await client.integrationInstalled('Gnome'))
    throw new Error('Changing KDE integration removed GNOME integration');
