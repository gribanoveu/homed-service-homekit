class HomeKit
{
    constructor(controller, instance)
    {
        this.controller = controller;
        this.service = 'homekit';
        this.status = null;
        this.content = document.querySelector('.content .container');
    }

    parseMessage(list, message)
    {
        if (list[0] != 'status')
            return;

        this.status = message;

        if (this.controller.service != this.service)
            return;

        this.showPage();
        this.updatePage();
    }

    updatePage()
    {
        document.querySelector('#serviceVersion').innerHTML = this.status?.version ? 'HomeKit ' + this.status.version : '<i>unknown</i>';
    }

    showPage()
    {
        this.controller.setPage(this.service);

        if (!this.status)
        {
            this.content.innerHTML = '<div class="pageLoader"></div>';
            return;
        }

        loadHTML('page.html', this, this.content, function()
        {
            const status = this.status;

            this.content.querySelector('.homekitCode').textContent = formatCode(status.code);
            this.content.querySelector('.homekitAddress').textContent = status.host + ':' + status.port;
            const statusLabel = this.content.querySelector('.homekitStatus');
            if (statusLabel)
                statusLabel.textContent = status.paired ? 'Paired' : 'Not paired';

            const loggingEnabled = status.logging !== false;
            const loggingLabel = this.content.querySelector('.homekitLogging');
            if (loggingLabel)
                loggingLabel.textContent = loggingEnabled ? 'Enabled' : 'Disabled';
            const loggingToggle = this.content.querySelector('.homekitLoggingToggle');
            if (loggingToggle)
            {
                loggingToggle.textContent = loggingEnabled ? 'Disable logging' : 'Enable logging';
                loggingToggle.addEventListener('click', () =>
                {
                    this.controller.socket.publish('command/' + this.service, {action: 'setLogging', enabled: !loggingEnabled});
                    loggingToggle.disabled = true;
                    loggingToggle.textContent = loggingEnabled ? 'Disabling…' : 'Enabling…';
                });
            }
            const clearLogs = this.content.querySelector('.homekitClearLogs');
            if (clearLogs)
            {
                clearLogs.addEventListener('click', () =>
                {
                    if (!window.confirm('Delete all HomeKit service log files?'))
                        return;
                    this.controller.socket.publish('command/' + this.service, {action: 'clearLogs'});
                    clearLogs.disabled = true;
                    clearLogs.textContent = 'Clearing…';
                    setTimeout(() =>
                    {
                        if (!document.body.contains(clearLogs))
                            return;
                        clearLogs.disabled = false;
                        clearLogs.textContent = 'Clear logs';
                    }, 1500);
                });
            }

            const restart = this.content.querySelector('.homekitRestart');
            if (restart)
            {
                restart.addEventListener('click', () =>
                {
                    this.controller.socket.publish('command/' + this.service, {action: 'restart'});
                    restart.disabled = true;
                    restart.textContent = 'Restarting…';
                });
            }

            const reset = this.content.querySelector('.homekitReset');
            if (reset)
            {
                reset.disabled = !status.paired;
                reset.addEventListener('click', () =>
                {
                    if (!window.confirm('Reset HomeKit pairing? The bridge will be removed from Apple Home and must be paired again; device names and ids are kept.'))
                        return;
                    this.controller.socket.publish('command/' + this.service, {action: 'resetPairing'});
                    reset.disabled = true;
                    reset.textContent = 'Resetting…';
                });
            }

            const qr = this.content.querySelector('.homekitQr');
            if (qr)
            {
                const svg = status.setup_uri && typeof window.homedHomeKitQrSvg == 'function'
                    ? window.homedHomeKitQrSvg(status.setup_uri)
                    : '';
                qr.innerHTML = svg;
                qr.style.display = svg ? '' : 'none';
            }

            const devices = this.content.querySelector('.homekitDevices tbody');
            devices.innerHTML = null;

            (status.devices ?? []).forEach(device =>
            {
                const row = devices.insertRow();

                const nameCell = row.insertCell();
                const nameView = document.createElement('div');
                nameView.classList.add('homekitNameView');

                const nameText = document.createElement('span');
                nameText.classList.add('homekitDeviceNameText');
                nameText.textContent = device.name;

                const editName = document.createElement('button');
                editName.type = 'button';
                editName.classList.add('homekitEditName');
                editName.title = 'Rename device';
                editName.setAttribute('aria-label', 'Rename device');
                editName.textContent = '✎';

                nameView.append(nameText, editName);

                const originalLink = document.createElement('a');
                originalLink.classList.add('homekitHomedName');
                const endpointParts = String(device.endpoint).split('/');
                const service = endpointParts[0] ?? '';
                const deviceId = endpointParts[1] ?? '';
                originalLink.href = `${window.location.origin}/#${service}?device=${deviceId}`;
                originalLink.textContent = device.original_name || device.name;
                originalLink.title = 'Open in HOMEd Web';

                const nameEdit = document.createElement('div');
                nameEdit.classList.add('homekitNameEdit');
                nameEdit.hidden = true;

                const nameInput = document.createElement('input');
                nameInput.type = 'text';
                nameInput.classList.add('homekitDeviceName');
                nameInput.value = device.name;
                nameInput.maxLength = 64;
                nameInput.setAttribute('aria-label', 'HomeKit device name');

                const saveName = document.createElement('button');
                saveName.type = 'button';
                saveName.classList.add('homekitSaveName');
                saveName.textContent = 'Save';

                const cancelName = document.createElement('button');
                cancelName.type = 'button';
                cancelName.classList.add('homekitCancelName');
                cancelName.textContent = 'Cancel';

                const nameError = document.createElement('div');
                nameError.classList.add('homekitNameError');

                const closeEditor = (reset) =>
                {
                    if (reset)
                        nameInput.value = device.name;
                    nameError.textContent = '';
                    nameEdit.hidden = true;
                    nameView.hidden = false;
                };

                editName.addEventListener('click', () =>
                {
                    nameView.hidden = true;
                    nameEdit.hidden = false;
                    nameInput.focus();
                    nameInput.select();
                });

                cancelName.addEventListener('click', () =>
                {
                    closeEditor(true);
                    editName.focus();
                });

                const submitName = () =>
                {
                    const value = nameInput.value.trim();
                    const problem = this.validateDeviceName(value, nameInput);
                    if (problem)
                    {
                        nameError.textContent = problem;
                        nameInput.focus();
                        return;
                    }
                    nameError.textContent = '';
                    nameInput.disabled = true;
                    saveName.disabled = true;
                    cancelName.disabled = true;
                    saveName.textContent = 'Saving…';
                    this.controller.socket.publish('command/' + this.service, {action: 'renameDevice', endpoint: device.endpoint, name: value});
                    setTimeout(() =>
                    {
                        if (!document.body.contains(saveName) || !saveName.disabled)
                            return;
                        nameInput.disabled = false;
                        saveName.disabled = false;
                        cancelName.disabled = false;
                        saveName.textContent = 'Save';
                        nameError.textContent = 'No response from the service; check the log.';
                    }, 12000);
                };

                nameInput.addEventListener('input', () => { nameError.textContent = ''; });
                nameInput.addEventListener('keydown', event =>
                {
                    if (event.key == 'Enter')
                    {
                        event.preventDefault();
                        submitName();
                    }
                    else if (event.key == 'Escape')
                    {
                        event.preventDefault();
                        closeEditor(true);
                        editName.focus();
                    }
                });
                saveName.addEventListener('click', submitName);

                nameEdit.append(nameInput, saveName, cancelName, nameError);
                const nameBox = document.createElement('div');
                nameBox.classList.add('homekitNameBox');
                nameBox.append(nameView, nameEdit, originalLink);
                nameCell.append(nameBox);

                const endpoint = row.insertCell();
                endpoint.textContent = device.endpoint;
                endpoint.classList.add('value');

                row.insertCell().textContent = device.kind == 'light' ? 'Lightbulb' : device.kind == 'sensor' ? 'Sensor' : device.kind == 'thermostat' ? 'Thermostat' : device.kind == 'cover' ? 'Cover' : device.kind == 'button' ? 'Button' : device.kind == 'ir_button' ? 'IR Button' : 'Switch';
            });

            this.updatePage();
        });
    }

    validateDeviceName(value, input)
    {
        if (!value)
            return 'Name must not be empty';
        if ([...value].length > 64)
            return 'Name must be at most 64 characters';
        if (/[\u0000-\u001f\u007f()]/.test(value))
            return 'Name must not contain parentheses or control characters';
        const duplicate = [...this.content.querySelectorAll('.homekitDeviceName')]
            .some(other => other !== input && !other.closest('.homekitNameEdit').hidden && other.value.trim() == value);
        if (duplicate)
            return 'Another device already has this name';
        return null;
    }
}

function formatCode(code)
{
    const digits = String(code ?? '').replace(/\D/g, '');
    return digits.length == 8 ? `${digits.slice(0, 4)} - ${digits.slice(4)}` : (code ?? '');
}

HomeKit.serviceName = 'homekit';
HomeKit.shortName = 'homekit';
registerPlugin(HomeKit);
